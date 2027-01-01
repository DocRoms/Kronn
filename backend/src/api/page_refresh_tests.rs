//! KT-2523 — who decides that a page's data is filled again.
use super::*;
use crate::models::LivePageDatasetRefresh as Refresh;
use crate::uptests::db__live_page_action_trusts__tests::tests::{
    block, setup, workflow, BOUND, PAGE,
};

const FIXED: &str = r#"[{"name":"ticket","provenance":"agent_suggestion","value":"T-1"}]"#;

fn filling(id: &str, ticket: bool) -> Workflow {
    let mut workflow = workflow();
    workflow.id = id.into();
    workflow.name = format!("Fill by {id}");
    workflow.steps[0].step_type = crate::models::StepType::PublishPageData;
    workflow.steps[0].page_publish = serde_json::from_value(serde_json::json!({
        "page_id": PAGE, "writes": [{"dataset": "todo", "operation": "replace"}]
    }))
    .unwrap();
    if !ticket {
        workflow.variables.clear();
    }
    workflow
}

async fn state(workflow: Workflow, html: String) -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    let mut config = crate::core::config::default_config();
    config.encryption_secret = Some(crate::core::crypto::generate_secret());
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(config));
    let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
    write(&state, move |conn| setup(conn, &workflow, None, &html)).await;
    state
}

async fn write(state: &AppState, change: impl FnOnce(&Connection) + Send + 'static) {
    let change = move |conn: &Connection| {
        change(conn);
        Ok(())
    };
    state.db.with_conn(change).await.unwrap();
}

async fn ask(state: &AppState, name: &str, confirmed: Option<&str>) -> Refresh {
    let confirmed = confirmed.map(str::to_owned);
    let answer = answer(state, PAGE.into(), name.into(), confirmed).await;
    answer.data.unwrap_or_else(|| panic!("{:?}", answer.error))
}

fn reason(refresh: &Refresh) -> Option<DatasetRefreshRefusal> {
    match refresh {
        Refresh::Refused { reason, .. } => Some(*reason),
        _ => None,
    }
}

fn seen_of(refresh: Refresh) -> String {
    match refresh {
        Refresh::Confirm { seen, .. } => seen,
        other => panic!("no card: {other:?}"),
    }
}

async fn runs(state: &AppState) -> i64 {
    let count = |conn: &Connection| {
        Ok(conn.query_row("SELECT COUNT(*) FROM workflow_runs", [], |row| row.get(0))?)
    };
    state.db.with_conn(count).await.unwrap()
}

/// A person approves each of the page's actions, as the panel does.
async fn approve_all(state: &AppState) {
    use crate::api::live_page_actions::{trust, trusts_for_live_page, TrustLivePageActionRequest};
    let offers = || trusts_for_live_page(State(state.clone()), Path(PAGE.into()));
    for offer in offers().await.0.data.unwrap() {
        let fingerprint = offer.fingerprint.expect("eligible");
        let request = Json(TrustLivePageActionRequest { fingerprint });
        let (state, id) = (State(state.clone()), Path(offer.action_id));
        let Json(approved) = trust(state, None, None, id, request).await;
        assert!(approved.success, "{:?}", approved.error);
    }
    assert!(offers().await.0.data.unwrap().iter().all(|o| o.active));
}

#[tokio::test]
async fn a_refresh_runs_the_one_workflow_that_fills_the_data_or_says_why_not() {
    let state = state(filling("wf-move", false), String::new()).await;
    assert_eq!(reason(&ask(&state, "gone", None).await), Some(NotFound));

    write(&state, |conn| {
        let mut foreign = filling("wf-foreign", false);
        conn.execute("INSERT INTO projects (id, name, path, created_at, updated_at) VALUES ('p', 'p', '/p', '', '')", [])
            .expect("a project");
        foreign.project_id = Some("p".into());
        crate::db::workflows::insert_workflow(conn, &foreign).expect("a workflow");
    })
    .await;
    // Another project's workflow is out of reach: still one.
    assert!(
        matches!(ask(&state, "todo", None).await, Refresh::Confirm { workflow_name, .. }
        if workflow_name == "Fill by wf-move")
    );

    write(&state, |conn| {
        let second = filling("wf-second", false);
        crate::db::workflows::insert_workflow(conn, &second).expect("a workflow");
    })
    .await;
    assert_eq!(
        reason(&ask(&state, "todo", None).await),
        Some(MultipleProducers)
    );

    write(&state, |conn| {
        conn.execute("UPDATE workflows SET enabled = 0", [])
            .expect("switched off");
    })
    .await;
    assert_eq!(reason(&ask(&state, "todo", None).await), Some(NoProducer));
    assert_eq!(runs(&state).await, 0);
}

/// Settings a step kept from when it published: it publishes nothing now.
#[tokio::test]
async fn a_step_of_another_type_fills_nothing() {
    let mut left = filling("wf-move", false);
    left.steps[0].step_type = crate::models::StepType::JsonData;
    let state = state(left, String::new()).await;
    assert_eq!(reason(&ask(&state, "todo", None).await), Some(NoProducer));
}

/// The workflow is read, edited, then the transaction opens: what was shown is not what it finds.
#[tokio::test]
async fn an_edit_between_the_reading_and_the_start_stops_the_run() {
    let state = state(filling("wf-move", false), String::new()).await;
    let shown = seen_of(ask(&state, "todo", None).await);
    write(&state, move |conn| {
        let (_, snapshot) = producer(conn, PAGE, "todo").expect("read").expect("one");
        assert!(admitted(conn, PAGE, "todo", &snapshot, &shown).expect("compared"));
        conn.execute("UPDATE workflows SET name = 'Renamed'", [])
            .expect("edited");
        assert!(!admitted(conn, PAGE, "todo", &snapshot, &shown).expect("compared"));
    })
    .await;
}

#[tokio::test]
async fn without_an_approval_a_person_confirms_the_very_workflow_that_runs() {
    let state = state(filling("wf-move", false), String::new()).await;
    let seen = seen_of(ask(&state, "todo", None).await);
    assert_eq!(runs(&state).await, 0, "a card runs nothing");

    write(&state, |conn| {
        conn.execute("UPDATE workflows SET name = 'Renamed'", [])
            .expect("edited");
    })
    .await;
    let now = seen_of(ask(&state, "todo", Some(&seen)).await);
    assert_ne!(now, seen);
    assert_eq!(runs(&state).await, 0, "what was confirmed is gone");

    let launched = ask(&state, "todo", Some(&now)).await;
    assert!(matches!(launched, Refresh::Launched { .. }), "{launched:?}");
    assert_eq!(runs(&state).await, 1);
}

/// The last check is in the transaction that starts the run.
#[tokio::test]
async fn a_workflow_edited_after_the_click_does_not_run() {
    let state = state(filling("wf-move", false), String::new()).await;
    let seen = seen_of(ask(&state, "todo", None).await);
    let (page, mut read) = {
        let read = |conn: &Connection| producer(conn, PAGE, "todo");
        state.db.with_conn(read).await.unwrap().unwrap()
    };
    read.name = "As read before the edit".into();
    write(&state, |conn| {
        conn.execute("UPDATE workflows SET name = 'Renamed'", [])
            .expect("edited");
    })
    .await;
    let answer = launch(&state, page, read, "todo".into(), seen).await;
    assert_eq!(reason(&answer.data.unwrap()), Some(Failed));
    assert_eq!(runs(&state).await, 0);
}

#[tokio::test]
async fn an_approval_is_that_of_one_action_and_of_its_values() {
    // Values only a click on a row gives, or that nobody gives.
    for html in [String::new(), block("todo-move", BOUND)] {
        let state = state(filling("wf-move", true), html).await;
        approve_all(&state).await;
        let asked = ask(&state, "todo", None).await;
        assert_eq!(reason(&asked), Some(MissingVariables), "{asked:?}");
    }
    // Two approvals of one workflow: neither stands for the refresh.
    let two = block("one", FIXED) + &block("two", &FIXED.replace("T-1", "T-2"));
    let state = state(filling("wf-move", true), two).await;
    approve_all(&state).await;
    let asked = ask(&state, "todo", None).await;
    assert_eq!(reason(&asked), Some(MissingVariables));
    assert_eq!(runs(&state).await, 0);

    write(&state, |conn| {
        use crate::db::live_page_action_trusts::{list_for_page, revoke};
        let offers = list_for_page(conn, PAGE).expect("the offers");
        revoke(conn, &offers[1].action_id).expect("withdrawn");
    })
    .await;
    let launched = ask(&state, "todo", None).await;
    assert!(matches!(launched, Refresh::Launched { .. }), "{launched:?}");
    assert_eq!(runs(&state).await, 1);
}

#[tokio::test]
async fn an_agent_never_asks_for_a_refresh() {
    let route = "/api/pages/{id}/datasets/{name}/refresh";
    assert!(crate::core::bridge_token::route_for("POST", route).is_none());
    let state = state(filling("wf-move", false), String::new()).await;
    let caller = BridgeCaller {
        token_id: "t".into(),
        project: None,
        own_discussions: vec![],
        own_run: None,
        agent: None,
        room_agent_of: Vec::new(),
        own_execution: None,
        own_sessions: Vec::new(),
        full_access: true,
    };
    let Json(refused) = refresh(
        State(state.clone()),
        Some(Extension(caller)),
        None,
        Path((PAGE.into(), "todo".into())),
        Json(Default::default()),
    )
    .await;
    assert!(!refused.success);
}
