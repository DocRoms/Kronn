//! KT-2774 — who decides a Gate a page shows, and for how long.
use super::*;
use crate::models::StepType;
use crate::uptests::db__live_page_action_trusts__tests::tests::{calling, setup, PAGE};
use PageGateDecision::{Confirm, Decided};

const GATE: &str = "review";

async fn write<T: Send + 'static>(
    state: &AppState,
    change: impl FnOnce(&Connection) -> T + Send + 'static,
) -> T {
    let change = move |conn: &Connection| Ok(change(conn));
    state.db.with_conn(change).await.unwrap()
}

fn gated() -> Workflow {
    let mut workflow = calling("wf-gate", None);
    let mut gate = workflow.steps[0].clone();
    gate.name = GATE.into();
    gate.step_type = StepType::Gate;
    gate.json_data_payload = None;
    workflow.steps.push(gate);
    workflow
}

async fn state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    let config = crate::core::config::default_config();
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(config));
    let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
    write(&state, |conn| setup(conn, &gated(), None, "")).await;
    state
}

/// A run of `wf-gate`, pinned as a launch does, that waits on `step`.
async fn waiting(state: &AppState, id: &'static str, step: &'static str) {
    waiting_for(state, id, step, None).await;
}

/// The same for a project, as a launch of a workflow of no project from one.
async fn waiting_for(
    state: &AppState,
    id: &'static str,
    step: &'static str,
    project: Option<&'static str>,
) {
    write(state, move |conn| {
        let run: WorkflowRun = serde_json::from_value(serde_json::json!({
            "id": id, "workflow_id": "wf-gate", "project_id": project, "status": "WaitingApproval",
            "step_results": [], "tokens_used": 0, "started_at": chrono::Utc::now(),
            "run_type": "linear", "batch_total": 0, "batch_completed": 0,
            "batch_failed": 0, "batch_no_response": 0, "state": {}
        }))
        .expect("a run");
        crate::db::workflows::insert_run(conn, &run).expect("inserted");
        let mut workflow = crate::db::workflows::get_workflow(conn, "wf-gate")
            .expect("read")
            .expect("one");
        workflow.project_id = project.map(str::to_owned);
        let pinned = crate::workflows::run_pins::pin_or_load(conn, &workflow, &run);
        pinned.expect("read").expect("pinned");
    })
    .await;
    wait_again(state, id, step).await;
}

/// The run comes to wait on `step`, once more.
async fn wait_again(state: &AppState, id: &'static str, step: &'static str) {
    write(state, move |conn| {
        let mut run = crate::db::workflows::get_run(conn, id)
            .expect("read")
            .expect("one");
        let mut result = crate::workflows::safety::approval_result();
        result.step_name = step.into();
        result.started_at = Some(chrono::Utc::now());
        run.step_results.push(result);
        let steps = serde_json::to_string(&run.step_results).expect("text");
        let sql = "UPDATE workflow_runs SET step_results_json = ?1, status = 'WaitingApproval' WHERE id = ?2";
        conn.execute(sql, [&steps, id]).expect("waiting");
    })
    .await;
}

/// A request of the page as it is, on the run as it waits, like the host's.
async fn now(state: &AppState, mut request: DecidePageGateRequest) -> DecidePageGateRequest {
    let id = request.run_id.clone();
    (request.page_revision_id, request.wait_id) = write(state, move |conn| {
        let page = crate::db::live_pages::get_live_page(conn, PAGE).expect("read");
        let run = crate::db::workflows::get_run(conn, &id).expect("read");
        let wait = crate::db::workflows::gate_wait_id(&run.expect("one"));
        (page.expect("one").page.current_revision_id, wait)
    })
    .await;
    request
}

fn asking(run: &str, decision: &str) -> DecidePageGateRequest {
    DecidePageGateRequest {
        run_id: run.into(),
        gate_step: GATE.into(),
        page_revision_id: String::new(),
        wait_id: None,
        decision: decision.into(),
        comment: None,
        confirmed: None,
        remember: false,
    }
}

async fn ask(state: &AppState, mut request: DecidePageGateRequest) -> Answer {
    if request.page_revision_id.is_empty() {
        request = now(state, request).await;
    }
    answer(state, PAGE.into(), request).await
}

/// The card of `request`, or a panic.
async fn card(state: &AppState, request: &DecidePageGateRequest) -> (String, bool) {
    let answer = ask(state, request.clone()).await;
    match answer.data {
        Some(Confirm {
            seen, can_remember, ..
        }) => (seen, can_remember),
        other => panic!("no card: {other:?} {:?}", answer.error),
    }
}

async fn agree(state: &AppState, run: &str, decision: &str, remember: bool) -> Answer {
    let mut request = asking(run, decision);
    request.confirmed = Some(card(state, &request).await.0);
    request.remember = remember;
    ask(state, request).await
}

#[tokio::test]
async fn one_agreement_covers_that_answer_to_that_gate() {
    let state = state().await;
    waiting(&state, "run-1", GATE).await;
    let taken = agree(&state, "run-1", "reject", true).await;
    assert!(
        matches!(taken.data, Some(Decided { .. })),
        "{:?}",
        taken.error
    );

    // Another run waits at the same Gate: one click.
    waiting(&state, "run-2", GATE).await;
    let taken = ask(&state, asking("run-2", "reject")).await;
    assert!(
        matches!(taken.data, Some(Decided { .. })),
        "{:?}",
        taken.error
    );

    // The other answer was never agreed to.
    waiting(&state, "run-3", GATE).await;
    card(&state, &asking("run-3", "approve")).await;
    let Json(listed) = list(State(state.clone()), Path(PAGE.into())).await;
    let listed = listed.data.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].decision, "reject");
    assert_eq!(listed[0].subject, GATE);

    // The page has new code: it asks again, and the agreement is gone.
    write(&state, |conn| {
        crate::db::live_pages::update_live_page_html(conn, PAGE, "<p>new</p>", None)
            .expect("another revision");
    })
    .await;
    card(&state, &asking("run-3", "reject")).await;
    let Json(listed) = list(State(state), Path(PAGE.into())).await;
    assert!(listed.data.unwrap().is_empty());
}

#[tokio::test]
async fn an_edited_workflow_asks_again() {
    let state = state().await;
    waiting(&state, "run-1", GATE).await;
    agree(&state, "run-1", "reject", true).await;
    waiting(&state, "run-2", GATE).await;
    write(&state, |conn| {
        let mut edited = gated();
        edited.steps[0].name = "edited".into();
        crate::db::workflows::update_workflow(conn, &edited).expect("edited");
    })
    .await;
    // That run executes the old workflow: nothing to agree to for the next ones.
    let (_, can_remember) = card(&state, &asking("run-2", "reject")).await;
    assert!(!can_remember);
    waiting(&state, "run-3", GATE).await;
    let (_, can_remember) = card(&state, &asking("run-3", "reject")).await;
    assert!(can_remember);
}

/// The card of a first pass never decides the second one, which has the same name.
#[tokio::test]
async fn a_card_decides_the_wait_it_showed() {
    let state = state().await;
    waiting(&state, "run-1", GATE).await;
    let mut request = asking("run-1", "reject");
    request.confirmed = Some(card(&state, &request).await.0);
    wait_again(&state, "run-1", GATE).await;
    let refused = ask(&state, request).await;
    assert!(!refused.success);
    assert_eq!(refused.error_code.as_deref(), Some("conflict"));
    let status = write(&state, |conn| {
        let run = crate::db::workflows::get_run(conn, "run-1").expect("read");
        run.expect("one").status
    })
    .await;
    assert_eq!(status, crate::models::RunStatus::WaitingApproval);

    // With another comment than the one on the card either.
    let mut request = asking("run-1", "reject");
    request.confirmed = Some(card(&state, &request).await.0);
    request.comment = Some("other".into());
    assert!(!ask(&state, request).await.success);
}

/// The approval before a run starts is no step of the workflow.
#[tokio::test]
async fn the_safety_approval_always_asks() {
    let state = state().await;
    let step = crate::workflows::safety::APPROVAL_STEP;
    waiting(&state, "run-1", step).await;
    let mut request = asking("run-1", "reject");
    request.gate_step = step.into();
    let (seen, can_remember) = card(&state, &request).await;
    assert!(!can_remember);
    request.confirmed = Some(seen);
    request.remember = true;
    assert!(
        !ask(&state, request.clone()).await.success,
        "not remembered"
    );
    request.remember = false;
    assert!(ask(&state, request).await.success);
}

/// A comment tells what runs next what to do: the person reads each one on the card.
#[tokio::test]
async fn a_comment_is_always_shown_and_withdraws_nothing() {
    let state = state().await;
    waiting(&state, "run-1", GATE).await;
    agree(&state, "run-1", "reject", true).await;
    waiting(&state, "run-2", GATE).await;
    let mut request = asking("run-2", "reject");
    request.comment = Some("Rewrite the introduction".into());
    let (seen, can_remember) = card(&state, &request).await;
    assert!(!can_remember);
    request.confirmed = Some(seen);
    request.remember = true;
    assert!(!ask(&state, request).await.success);
    let taken = ask(&state, asking("run-2", "reject")).await;
    assert!(
        matches!(taken.data, Some(Decided { .. })),
        "{:?}",
        taken.error
    );
}

/// Under an approval too, a click is for the page and the wait it was made on.
#[tokio::test]
async fn an_agreement_never_decides_from_an_older_page_or_wait() {
    let state = state().await;
    waiting(&state, "run-1", GATE).await;
    agree(&state, "run-1", "reject", true).await;
    waiting(&state, "run-2", GATE).await;
    let before = now(&state, asking("run-2", "reject")).await;
    wait_again(&state, "run-2", GATE).await;
    assert!(!ask(&state, before.clone()).await.success, "the first pass");

    let mut unnamed = now(&state, asking("run-2", "reject")).await;
    unnamed.wait_id = None;
    card(&state, &unnamed).await;

    let mut older = now(&state, asking("run-2", "reject")).await;
    older.page_revision_id = "older".into();
    assert!(!ask(&state, older).await.success, "a tab left behind");
    // None of these withdrew the agreement.
    let taken = ask(&state, asking("run-2", "reject")).await;
    assert!(
        matches!(taken.data, Some(Decided { .. })),
        "{:?}",
        taken.error
    );
}

/// A page of no project decides in all: one answer covers one project, which the card names.
#[tokio::test]
async fn an_agreement_covers_the_runs_of_one_project() {
    let state = state().await;
    write(&state, |conn| {
        for id in ["p-a", "p-b"] {
            let sql = "INSERT INTO projects (id, name, path, created_at, updated_at)
                VALUES (?1, 'Name of ' || ?1, '/' || ?1, '', '')";
            conn.execute(sql, [id]).expect("a project");
        }
    })
    .await;
    for (run, project) in [
        ("run-a", "p-a"),
        ("run-b", "p-b"),
        ("run-c", "p-a"),
        ("run-d", "p-b"),
    ] {
        waiting_for(&state, run, GATE, Some(project)).await;
    }
    for (run, name) in [("run-a", "Name of p-a"), ("run-b", "Name of p-b")] {
        let Some(Confirm { project_name, .. }) = ask(&state, asking(run, "reject")).await.data
        else {
            panic!("no card for {run}");
        };
        assert_eq!(project_name.as_deref(), Some(name));
        let taken = agree(&state, run, "reject", true).await;
        assert!(taken.success, "{:?}", taken.error);
    }
    let Json(listed) = list(State(state.clone()), Path(PAGE.into())).await;
    let names = listed.data.unwrap().into_iter().map(|one| one.project_name);
    assert_eq!(names.flatten().count(), 2);
    for run in ["run-c", "run-d"] {
        let taken = ask(&state, asking(run, "reject")).await;
        assert!(
            matches!(taken.data, Some(Decided { .. })),
            "{run}: {:?}",
            taken.error
        );
    }
}
