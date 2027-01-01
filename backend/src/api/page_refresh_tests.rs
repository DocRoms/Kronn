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
    let request = RefreshLivePageDatasetRequest {
        confirmed: confirmed.map(str::to_owned),
        remember: false,
    };
    let answer = answer(state, PAGE.into(), name.into(), request).await;
    answer.data.unwrap_or_else(|| panic!("{:?}", answer.error))
}

fn card(seen: String) -> Allowed {
    Allowed::Card {
        seen,
        remember: None,
    }
}

/// A person confirms the card and ticks « do not ask again ».
async fn agree_for_good(state: &AppState) -> Refresh {
    let confirmed = Some(seen_of(ask(state, "todo", None).await));
    let request = RefreshLivePageDatasetRequest {
        confirmed,
        remember: true,
    };
    let answer = answer(state, PAGE.into(), "todo".into(), request).await;
    answer.data.unwrap_or_else(|| panic!("{:?}", answer.error))
}

async fn standing(state: &AppState) -> Vec<crate::models::LivePageApproval> {
    let listed = crate::api::page_gate::list(State(state.clone()), Path(PAGE.into())).await;
    listed.0.data.expect("listed")
}

/// As if the last refresh was a while ago.
async fn later(state: &AppState) {
    write(state, |conn| {
        conn.execute("UPDATE live_page_approvals SET used_at = NULL", [])
            .expect("aged");
    })
    .await;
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
    write(&state, move |conn| {
        let (page, snapshot) = producer(conn, PAGE, "todo").expect("read").expect("one");
        let shown = seen(&page, "todo", &snapshot, "covered").expect("digest");
        let holds = |covered: &str| {
            admitted(conn, PAGE, "todo", &snapshot, covered, &shown).expect("compared")
        };
        assert!(holds("covered"));
        assert!(!holds("what it runs was edited"));
        conn.execute("UPDATE workflows SET name = 'Renamed'", [])
            .expect("edited");
        assert!(!holds("covered"));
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
    let answer = launch(&state, page, read, "todo".into(), card(seen)).await;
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

/// KT-2774 — one agreement, then no card, until what it covered changes.
#[tokio::test]
async fn an_agreement_for_good_spares_the_next_cards() {
    let state = state(filling("wf-move", false), String::new()).await;
    assert!(matches!(
        agree_for_good(&state).await,
        Refresh::Launched { .. }
    ));
    let listed = standing(&state).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].subject, "todo");
    assert_eq!(listed[0].workflow_name, "Fill by wf-move");
    // The first run counts: a page that asks in a loop waits after it too.
    assert_eq!(reason(&ask(&state, "todo", None).await), Some(Busy));
    later(&state).await;

    assert!(matches!(
        ask(&state, "todo", None).await,
        Refresh::Launched { .. }
    ));
    // A page that asks in a loop does not start a run each time.
    assert_eq!(reason(&ask(&state, "todo", None).await), Some(Busy));
    assert_eq!(runs(&state).await, 2);

    // A new revision of the page names the same data: still agreed.
    later(&state).await;
    write(&state, |conn| {
        crate::db::live_pages::update_live_page_html(conn, PAGE, "<p>new</p>", None)
            .expect("another revision");
    })
    .await;
    assert!(matches!(
        ask(&state, "todo", None).await,
        Refresh::Launched { .. }
    ));

    later(&state).await;
    write(&state, |conn| {
        let mut edited = filling("wf-move", false);
        edited.steps[0].name = "edited".into();
        crate::db::workflows::update_workflow(conn, &edited).expect("edited");
    })
    .await;
    assert!(matches!(
        ask(&state, "todo", None).await,
        Refresh::Confirm { .. }
    ));
    assert!(standing(&state).await.is_empty());
    assert_eq!(runs(&state).await, 3);
}

#[tokio::test]
async fn an_agreement_for_good_is_withdrawn_by_a_person_only() {
    use crate::api::page_gate::revoke;
    let state = state(filling("wf-move", false), String::new()).await;
    agree_for_good(&state).await;
    let id = standing(&state).await.remove(0).id;
    let bridge = Some(Extension(BridgeCaller {
        token_id: "t".into(),
        project: None,
        own_discussions: vec![],
        own_run: None,
        agent: None,
        room_agent_of: Vec::new(),
        own_execution: None,
        own_sessions: Vec::new(),
        full_access: false,
    }));
    let path = || Path((PAGE.to_string(), id.clone()));
    let Json(refused) = revoke(State(state.clone()), bridge, None, path()).await;
    assert!(!refused.success);
    assert_eq!(standing(&state).await.len(), 1);
    let Json(done) = revoke(State(state.clone()), None, None, path()).await;
    assert_eq!(done.data, Some(true));
    assert!(matches!(
        ask(&state, "todo", None).await,
        Refresh::Confirm { .. }
    ));
    for (method, pattern) in [
        ("GET", "/api/pages/{id}/approvals"),
        ("DELETE", "/api/pages/{id}/approvals/{approval}"),
        ("POST", "/api/pages/{id}/gate-decisions"),
    ] {
        assert!(crate::core::bridge_token::route_for(method, pattern).is_none());
    }
}

/// Two steps: fill the data, then run an agent. The card says it always asks, and why.
#[tokio::test]
async fn a_workflow_with_an_agent_always_asks() {
    let mut workflow = filling("wf-move", false);
    let mut agent = workflow.steps[0].clone();
    agent.name = "write".into();
    agent.step_type = crate::models::StepType::Agent;
    agent.page_publish = None;
    workflow.steps.push(agent);
    let state = state(workflow, String::new()).await;
    let Refresh::Confirm {
        can_remember,
        always_asks,
        ..
    } = ask(&state, "todo", None).await
    else {
        panic!("no card");
    };
    assert!(!can_remember);
    assert_eq!(always_asks.as_deref(), Some("agent_step"));
}

/// A workflow that fills the data, then starts « wf-child ».
async fn starting_a_child() -> AppState {
    use crate::uptests::db__live_page_action_trusts__tests::tests::calling;
    let mut root = filling("wf-move", false);
    let trigger = Some((crate::models::StepType::TriggerWorkflow, "wf-child"));
    let mut call = calling("x", trigger).steps.remove(0);
    call.name = "start".into();
    root.steps.push(call);
    let state = state(root, String::new()).await;
    write(&state, |conn| {
        crate::db::workflows::insert_workflow(conn, &calling("wf-child", None)).expect("a child");
    })
    .await;
    state
}

/// The card names what it also runs, and is asked again when that changed meanwhile.
#[tokio::test]
async fn a_card_is_for_what_the_workflow_starts_too() {
    let state = starting_a_child().await;
    let card = ask(&state, "todo", None).await;
    let Refresh::Confirm { also_runs, .. } = &card else {
        panic!("no card");
    };
    assert_eq!(also_runs.len(), 1);
    write(&state, |conn| {
        let child = crate::db::workflows::get_workflow(conn, "wf-child").expect("read");
        let mut child = child.expect("one");
        child.steps[0].name = "edited".into();
        crate::db::workflows::update_workflow(conn, &child).expect("edited");
    })
    .await;
    let request = RefreshLivePageDatasetRequest {
        confirmed: Some(seen_of(card)),
        remember: true,
    };
    let again = answer(&state, PAGE.into(), "todo".into(), request).await;
    assert!(matches!(again.data, Some(Refresh::Confirm { .. })));
    assert_eq!(runs(&state).await, 0);
    assert!(standing(&state).await.is_empty());
}

/// Data deleted, or filled by a second workflow: what comes back is asked again.
#[tokio::test]
async fn an_agreement_ends_with_its_data_or_its_one_workflow() {
    let count = |conn: &Connection| -> i64 {
        let sql = "SELECT COUNT(*) FROM live_page_approvals";
        conn.query_row(sql, [], |row| row.get(0)).expect("counted")
    };
    let first = state(filling("wf-move", false), String::new()).await;
    agree_for_good(&first).await;
    write(&first, move |conn| {
        assert_eq!(count(conn), 1);
        conn.execute("DELETE FROM live_page_datasets WHERE name = 'todo'", [])
            .expect("deleted");
        assert_eq!(count(conn), 0);
    })
    .await;

    let second = state(filling("wf-move", false), String::new()).await;
    agree_for_good(&second).await;
    write(&second, |conn| {
        crate::db::workflows::insert_workflow(conn, &filling("wf-other", false)).expect("another");
    })
    .await;
    assert_eq!(
        reason(&ask(&second, "todo", None).await),
        Some(MultipleProducers)
    );
    write(&second, move |conn| assert_eq!(count(conn), 0)).await;
}

/// What the agreed run starts is held to the same agreement, from the very first one.
#[tokio::test]
async fn what_an_agreed_refresh_starts_stops_with_the_agreement() {
    use crate::db::live_page_approvals::{covers_triggered, REFRESH_LAUNCH};
    use crate::uptests::db__live_page_action_trusts__tests::tests::calling;
    let state = starting_a_child().await;
    let Refresh::Launched { run_id: first } = agree_for_good(&state).await else {
        panic!("not launched");
    };
    later(&state).await;
    let Refresh::Launched { run_id } = ask(&state, "todo", None).await else {
        panic!("a card");
    };
    let id = standing(&state).await.remove(0).id;
    let targets = vec![(calling("wf-child", None), None)];
    let profiles = crate::core::project_profile::resolve_for(&state.db, targets).await;
    let profiles = profiles.expect("read");
    write(&state, move |conn| {
        for run in [&first, &run_id] {
            let behind = crate::workflows::trigger_workflow_step::trusted_launch_behind(conn, run);
            assert_eq!(behind.expect("read"), Some(format!("{REFRESH_LAUNCH}{id}")));
        }
        let child = crate::db::workflows::get_workflow(conn, "wf-child")
            .expect("read")
            .expect("one");
        let held = |id: &str| covers_triggered(conn, id, &child, &profiles).expect("compared");
        assert!(held(&id));
        conn.execute("DELETE FROM live_page_approvals", [])
            .expect("withdrawn");
        assert!(!held(&id));
    })
    .await;
}
