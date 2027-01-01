//! KT-1492 — the gates that consult the trust level: an agent-written Quick
//! Exec and Exec step, a room scope request, the validations' reach. Each
//! asks under Standard, is granted under its level, and is journalled.

use axum::Json;

use crate::api::workflows::{approve_exec_steps_by_trust, create_as, WorkflowWriter};
use crate::db::trust::TrustOrigin;
use crate::models::*;
use crate::AppState;

fn state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
}

async fn set_level(state: &AppState, scope: TrustScope, id: Option<&str>, level: TrustLevel) {
    let id = id.map(str::to_owned);
    state
        .db
        .with_conn(move |conn| {
            crate::db::trust::set_level(conn, scope, id.as_deref(), level, "Romu")
        })
        .await
        .unwrap();
}

async fn grants_logged(state: &AppState, approval: TrustApproval) -> Vec<TrustAuditEntry> {
    state
        .db
        .with_conn(|conn| crate::db::trust::audit_entries(conn, 100))
        .await
        .unwrap()
        .into_iter()
        .filter(|entry| entry.event == "grant" && entry.approval == Some(approval))
        .collect()
}

fn quick_exec(command: &str, args: &[&str]) -> CreateQuickExecRequest {
    CreateQuickExecRequest {
        name: "Collect AWS".into(),
        icon: None,
        description: String::new(),
        project_id: None,
        command: command.into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        timeout_secs: Some(60),
        output_format: CollectQuickExecOutputFormat::Json,
        variables: vec![],
        unmodelled_args_approved: None,
        read: None,
    }
}

fn runs(item: &QuickExec) -> bool {
    let step = WorkflowStep {
        name: item.name.clone(),
        step_type: StepType::Exec,
        exec_command: Some(item.command.clone()),
        exec_args: item.args.clone(),
        exec_unmodelled_args_approved: item.unmodelled_args_approved,
        exec_agent_written: item.agent_written,
        ..Default::default()
    };
    crate::core::inline_code::runtime_refusal(&step).is_none()
}

fn room(id: &str) -> TrustOrigin {
    TrustOrigin::room(id)
}

/// KT-2212 (round 6) — a level approves an agent's line of its origin room's
/// own project only: never a global line, nor one from a room that does not
/// exist. The tests of a level's approval therefore save their line in project
/// `p` ([`at_home`]) from `rooms`, which this creates in that project.
async fn home(state: &AppState, rooms: &[&str]) {
    let rooms: Vec<String> = rooms.iter().map(|room| room.to_string()).collect();
    state
        .db
        .with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT OR IGNORE INTO projects(id, name, path, created_at, updated_at) \
                 VALUES ('p', 'p', '/tmp/p', ?1, ?1)",
                [&now],
            )?;
            for room in &rooms {
                conn.execute(
                    "INSERT OR IGNORE INTO discussions(id, title, project_id, created_at, updated_at) \
                     VALUES (?1, ?1, 'p', ?2, ?2)",
                    rusqlite::params![room, now],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

/// `line`, saved in project `p` (see [`home`]).
fn at_home(mut line: CreateQuickExecRequest) -> CreateQuickExecRequest {
    line.project_id = Some("p".into());
    line
}

#[tokio::test]
async fn an_agent_written_quick_exec_waits_under_standard() {
    let state = state();
    let line = quick_exec("aws", &["s3", "ls", "{{bucket}}"]);
    let created = crate::api::quick_execs::create_as_in(state.clone(), line, true, room("r"))
        .await
        .0
        .data
        .unwrap();
    assert_eq!(created.agent_written, Some(true));
    assert_eq!(created.unmodelled_args_approved, None);
    assert!(!runs(&created));
    assert!(grants_logged(&state, TrustApproval::QuickExecLine)
        .await
        .is_empty());
}

/// KT-1490 (#412): under Trusted the line is active at once and journalled.
#[tokio::test]
async fn under_trusted_an_agent_written_quick_exec_is_active_at_once_and_journalled() {
    let state = state();
    home(&state, &["r"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let line = at_home(quick_exec("aws", &["s3", "ls", "{{bucket}}"]));
    let response = crate::api::quick_execs::create_as_in(state.clone(), line, true, room("r"))
        .await
        .0;
    assert!(response.success, "{:?}", response.error);
    assert!(response.notice.is_none(), "nothing waits for a human");
    let created = response.data.unwrap();
    assert_eq!(created.unmodelled_args_approved, Some(true));
    assert_eq!(
        created.agent_written,
        Some(true),
        "the line is still the agent's"
    );
    assert!(runs(&created));
    let journal = grants_logged(&state, TrustApproval::QuickExecLine).await;
    assert_eq!(journal.len(), 1);
    assert!(journal[0].subject.contains("Collect AWS"));
    assert!(journal[0].detail.contains("granted by trust level trusted"));
    assert_eq!(journal[0].discussion_id.as_deref(), Some("r"));
}

#[tokio::test]
async fn an_agent_edit_to_another_line_is_active_at_once_under_trusted_too() {
    let state = state();
    home(&state, &["r"]).await;
    let line = at_home(quick_exec("aws", &["s3", "ls", "{{bucket}}"]));
    let created = crate::api::quick_execs::create_as_in(state.clone(), line, true, room("r"))
        .await
        .0
        .data
        .unwrap();
    assert!(!runs(&created));
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let edited = crate::api::quick_execs::update_as_in(
        state.clone(),
        created.id,
        at_home(quick_exec(
            "aws",
            &["s3", "ls", "{{bucket}}", "--recursive"],
        )),
        true,
        room("r"),
    )
    .await
    .0
    .data
    .unwrap();
    assert!(runs(&edited));
    assert_eq!(
        grants_logged(&state, TrustApproval::QuickExecLine)
            .await
            .len(),
        1
    );
}

#[tokio::test]
async fn a_room_set_to_standard_keeps_its_quick_execs_waiting_under_a_full_instance() {
    let state = state();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Standard).await;
    let created = crate::api::quick_execs::create_as_in(
        state.clone(),
        quick_exec("aws", &["s3", "ls", "{{bucket}}"]),
        true,
        room("r"),
    )
    .await
    .0
    .data
    .unwrap();
    assert!(!runs(&created), "the narrowest explicit setting wins");
    assert!(grants_logged(&state, TrustApproval::QuickExecLine)
        .await
        .is_empty());
}

#[tokio::test]
async fn a_hard_refusal_stays_refused_under_full_access() {
    let state = state();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    // A value interpolated in program text is never data, whatever the level.
    let response = crate::api::quick_execs::create_as_in(
        state.clone(),
        quick_exec("python3", &["-c", "print('{{ticket}}')"]),
        true,
        room("r"),
    )
    .await
    .0;
    assert!(!response.success);
    assert!(grants_logged(&state, TrustApproval::QuickExecLine)
        .await
        .is_empty());
}

#[tokio::test]
async fn a_human_save_is_never_a_trust_grant() {
    let state = state();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    let created = crate::api::quick_execs::create_as_in(
        state.clone(),
        quick_exec("aws", &["s3", "ls", "{{bucket}}"]),
        false,
        TrustOrigin::default(),
    )
    .await
    .0;
    assert!(!created.success || created.data.unwrap().agent_written.is_none());
    assert!(grants_logged(&state, TrustApproval::QuickExecLine)
        .await
        .is_empty());
}

fn exec_workflow(args: serde_json::Value) -> CreateWorkflowRequest {
    serde_json::from_value(serde_json::json!({
        "name": "plan wf", "project_id": null, "trigger": {"type": "Manual"},
        "exec_allowlist": ["aws"],
        "steps": [{
            "name": "list", "step_type": {"type": "Exec"}, "exec_command": "aws",
            "exec_args": args
        }]
    }))
    .unwrap()
}

/// [`exec_workflow`] in project `p`, with room `r` in it (KT-2212, round 10:
/// a level never approves a step of a workflow with no project).
async fn exec_workflow_at_home(state: &AppState, args: serde_json::Value) -> CreateWorkflowRequest {
    home(state, &["r"]).await;
    let mut request = exec_workflow(args);
    request.project_id = Some("p".into());
    request
}

#[tokio::test]
async fn an_agent_written_exec_step_waits_under_standard_and_runs_under_trusted() {
    let state = state();
    let args = serde_json::json!(["s3", "ls", "{{x}}"]);
    let Json(waiting) = create_as(
        state.clone(),
        exec_workflow(args.clone()),
        WorkflowWriter::Agent,
    )
    .await;
    let waiting = approve_exec_steps_by_trust(&state, waiting, &room("r")).await;
    let step = &waiting.data.unwrap().steps[0];
    assert_eq!(step.exec_unmodelled_args_approved, None);
    assert!(crate::core::inline_code::runtime_refusal(step).is_some());

    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    // KT-2212 (round 10): a workflow with no project is never the level's.
    let Json(global) = create_as(
        state.clone(),
        exec_workflow(args.clone()),
        WorkflowWriter::Agent,
    )
    .await;
    let global = approve_exec_steps_by_trust(&state, global, &room("r")).await;
    assert_eq!(global.data.unwrap().steps[0].exec_approved_by_trust, None);
    // The same workflow in project `p`, from its room `r`.
    home(&state, &["r"]).await;
    let mut in_project = exec_workflow(args);
    in_project.project_id = Some("p".into());
    let Json(created) = create_as(state.clone(), in_project, WorkflowWriter::Agent).await;
    let granted = approve_exec_steps_by_trust(&state, created, &room("r")).await;
    assert!(granted.notice.is_none(), "{:?}", granted.notice);
    let workflow = granted.data.unwrap();
    let step = &workflow.steps[0];
    assert_eq!(step.exec_unmodelled_args_approved, Some(true));
    assert_eq!(step.exec_agent_written, Some(true));
    assert_eq!(crate::core::inline_code::runtime_refusal(step), None);
    assert!(
        !workflow.enabled,
        "an agent's workflow still starts disabled"
    );
    // Persisted, not only returned.
    let id = workflow.id.clone();
    let stored = state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.steps[0].exec_unmodelled_args_approved, Some(true));
    let journal = grants_logged(&state, TrustApproval::ExecStepLine).await;
    assert_eq!(journal.len(), 1);
    assert_eq!(journal[0].object_kind.as_deref(), Some("workflow_step"));
    assert_eq!(journal[0].object_id.as_deref(), Some(workflow.id.as_str()));
    assert_eq!(journal[0].object_ref.as_deref(), Some("list"));
    assert!(
        journal[0].active,
        "the grant holds until its level is lowered"
    );
    assert_eq!(
        step.exec_approved_by_trust,
        Some(true),
        "the step runs under the level's sandbox"
    );
}

/// Autoreview 🟡 2: an agent in a room with no level that edits a Full workflow
/// gets nothing from that workflow's level.
#[tokio::test]
async fn a_room_with_no_level_does_not_take_the_level_of_the_workflow_it_edits() {
    let state = state();
    let Json(created) = create_as(
        state.clone(),
        exec_workflow(serde_json::json!(["s3", "ls", "{{x}}"])),
        WorkflowWriter::Agent,
    )
    .await;
    let id = created.data.as_ref().unwrap().id.clone();
    set_level(&state, TrustScope::Workflow, Some(&id), TrustLevel::Full).await;
    let result = approve_exec_steps_by_trust(&state, created, &room("r")).await;
    let step = &result.data.unwrap().steps[0];
    assert_eq!(step.exec_unmodelled_args_approved, None);
    assert_eq!(step.exec_approved_by_trust, None);
    assert!(grants_logged(&state, TrustApproval::ExecStepLine)
        .await
        .is_empty());
}

/// The room's own level still decides for an agent editing a workflow.
#[tokio::test]
async fn the_room_level_decides_for_an_agent_editing_a_workflow() {
    let state = state();
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Trusted).await;
    let Json(created) = create_as(
        state.clone(),
        exec_workflow_at_home(&state, serde_json::json!(["s3", "ls", "{{x}}"])).await,
        WorkflowWriter::Agent,
    )
    .await;
    let id = created.data.as_ref().unwrap().id.clone();
    set_level(
        &state,
        TrustScope::Workflow,
        Some(&id),
        TrustLevel::Standard,
    )
    .await;
    let result = approve_exec_steps_by_trust(&state, created, &room("r")).await;
    assert_eq!(
        result.data.unwrap().steps[0].exec_unmodelled_args_approved,
        Some(true)
    );
}

async fn stored_quick_exec(state: &AppState, id: &str) -> QuickExec {
    let id = id.to_owned();
    state
        .db
        .with_conn(move |conn| crate::db::quick_execs::get_quick_exec(conn, &id))
        .await
        .unwrap()
        .unwrap()
}

async fn withdrawn_logged(state: &AppState) -> Vec<TrustAuditEntry> {
    state
        .db
        .with_conn(|conn| crate::db::trust::audit_entries(conn, 100))
        .await
        .unwrap()
        .into_iter()
        .filter(|entry| entry.event == "withdrawn")
        .collect()
}

/// Autoreview 🔴 1 + 🟡 3: the line a level approved is marked, so it runs under
/// the level's sandbox, and lowering the level takes the approval back.
#[tokio::test]
async fn a_level_approved_quick_exec_is_marked_and_lowering_the_level_takes_it_back() {
    let state = state();
    home(&state, &["r"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let created = crate::api::quick_execs::create_as_in(
        state.clone(),
        at_home(quick_exec("aws", &["s3", "ls", "{{bucket}}"])),
        true,
        room("r"),
    )
    .await
    .0
    .data
    .unwrap();
    assert_eq!(created.approved_by_trust, Some(true));
    let journal = grants_logged(&state, TrustApproval::QuickExecLine).await;
    assert_eq!(journal[0].object_kind.as_deref(), Some("quick_exec"));
    assert_eq!(journal[0].object_id.as_deref(), Some(created.id.as_str()));
    assert!(runs(&stored_quick_exec(&state, &created.id).await));

    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;

    let stored = stored_quick_exec(&state, &created.id).await;
    assert_eq!(stored.unmodelled_args_approved, None);
    assert_eq!(stored.approved_by_trust, None);
    assert!(!runs(&stored), "the line waits for a human again");
    let taken_back = withdrawn_logged(&state).await;
    assert_eq!(taken_back.len(), 1);
    assert_eq!(
        taken_back[0].object_id.as_deref(),
        Some(created.id.as_str())
    );
}

#[tokio::test]
// Its form save asks no proof only while nothing is enrolled: kept apart from
// the tests that enrol an authenticator (global state).
#[serial_test::serial]
async fn a_human_save_never_carries_the_mark_and_a_changed_line_loses_it() {
    let state = state();
    home(&state, &["r"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let created = crate::api::quick_execs::create_as_in(
        state.clone(),
        at_home(quick_exec("aws", &["s3", "ls", "{{bucket}}"])),
        true,
        room("r"),
    )
    .await
    .0
    .data
    .unwrap();
    assert_eq!(created.approved_by_trust, Some(true));

    // The mark is the server's: a request cannot forge it. A human's re-save of
    // the very execution keeps it as the level's (KT-2212, round 3): a form save
    // is never a human activation, so the line stays under the sandbox.
    let mut same = at_home(quick_exec("aws", &["s3", "ls", "{{bucket}}"]));
    same.unmodelled_args_approved = Some(true);
    let kept = crate::api::quick_execs::update_as_in(
        state.clone(),
        created.id.clone(),
        same,
        false,
        TrustOrigin::default(),
    )
    .await
    .0
    .data
    .unwrap();
    assert_eq!(kept.unmodelled_args_approved, Some(true));
    assert_eq!(kept.approved_by_trust, Some(true));

    // A human's edit of the line, box ticked, is the human's own activation
    // (the HTTP route asks the strong proof for it, and only it carries one:
    // round 5): no mark, and the line stays the agent's (KT-2212, round 4).
    let kept = stored_quick_exec(&state, &created.id).await;
    let (_, saved) = human_form_put(&state, &kept, |form| {
        form.args.push("--recursive".into());
        form.unmodelled_args_approved = Some(true);
    })
    .await;
    assert_eq!(saved["success"], true, "{saved}");
    let human = stored_quick_exec(&state, &created.id).await;
    assert_eq!(human.unmodelled_args_approved, Some(true));
    assert_eq!(human.approved_by_trust, None);
    assert_eq!(human.agent_written, Some(true), "still the agent's code");

    // And a level lowered afterwards leaves a human's approval alone.
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;
    assert_eq!(
        stored_quick_exec(&state, &created.id)
            .await
            .unmodelled_args_approved,
        Some(true)
    );
}

#[tokio::test]
async fn a_level_approved_exec_step_is_taken_back_when_the_level_is_lowered() {
    let state = state();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let Json(created) = create_as(
        state.clone(),
        exec_workflow_at_home(&state, serde_json::json!(["s3", "ls", "{{x}}"])).await,
        WorkflowWriter::Agent,
    )
    .await;
    let granted = approve_exec_steps_by_trust(&state, created, &room("r")).await;
    let workflow = granted.data.unwrap();
    assert_eq!(workflow.steps[0].exec_approved_by_trust, Some(true));

    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;

    let id = workflow.id.clone();
    let stored = state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.steps[0].exec_unmodelled_args_approved, None);
    assert_eq!(stored.steps[0].exec_approved_by_trust, None);
    assert!(crate::core::inline_code::runtime_refusal(&stored.steps[0]).is_some());
    let taken_back = withdrawn_logged(&state).await;
    assert_eq!(taken_back.len(), 1);
    assert_eq!(taken_back[0].object_kind.as_deref(), Some("workflow_step"));
    assert_eq!(taken_back[0].object_ref.as_deref(), Some("list"));
}

/// An agent's later save of the very step a level approved keeps the approval
/// and the mark; any other line loses both.
#[tokio::test]
async fn an_agent_save_keeps_the_mark_only_on_the_line_a_level_approved() {
    let state = state();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let Json(created) = create_as(
        state.clone(),
        exec_workflow_at_home(&state, serde_json::json!(["s3", "ls", "{{x}}"])).await,
        WorkflowWriter::Agent,
    )
    .await;
    let workflow = approve_exec_steps_by_trust(&state, created, &room("r"))
        .await
        .data
        .unwrap();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;
    // Re-approve by hand to see a human's approval carry no mark.
    let id = workflow.id.clone();
    state
        .db
        .with_conn(move |conn| {
            let mut stored = crate::db::workflows::get_workflow(conn, &id)?
                .ok_or_else(|| anyhow::anyhow!("workflow {id} vanished"))?;
            stored.steps[0].exec_unmodelled_args_approved = Some(true);
            crate::db::workflows::update_workflow_as_agent(conn, &stored)?;
            Ok(())
        })
        .await
        .unwrap();
    let mut steps = workflow.steps.clone();
    steps[0].exec_approved_by_trust = Some(true); // a forged mark
    let stored = state
        .db
        .with_conn({
            let id = workflow.id.clone();
            move |conn| crate::db::workflows::get_workflow(conn, &id)
        })
        .await
        .unwrap()
        .unwrap();
    crate::api::workflows::mark_line_writers(&mut steps, &stored.steps, WorkflowWriter::Agent);
    assert_eq!(
        steps[0].exec_approved_by_trust, None,
        "the mark never comes from the request"
    );

    // Stored with the mark: the same lines, still approved, keep it; a changed
    // line (or one no longer approved) does not.
    let mut marked = stored.steps.clone();
    marked[0].exec_approved_by_trust = Some(true);
    let mut same = marked.clone();
    crate::api::workflows::mark_line_writers(&mut same, &marked, WorkflowWriter::Agent);
    assert_eq!(same[0].exec_approved_by_trust, Some(true));
    let mut changed = marked.clone();
    changed[0].exec_args.push("--recursive".into());
    crate::api::workflows::mark_line_writers(&mut changed, &marked, WorkflowWriter::Agent);
    assert_eq!(changed[0].exec_approved_by_trust, None);
    let mut unapproved = marked.clone();
    unapproved[0].exec_unmodelled_args_approved = None;
    crate::api::workflows::mark_line_writers(&mut unapproved, &marked, WorkflowWriter::Agent);
    assert_eq!(unapproved[0].exec_approved_by_trust, None);
}

/// KT-2212 — a static line an agent wrote (`cat <data>/encryption_key`).
fn static_agent_line() -> CreateQuickExecRequest {
    quick_exec("cat", &["/data/encryption_key"])
}

/// The run of a saved Quick Exec, through the `/run` handler.
async fn run_saved(state: &AppState, id: &str) -> RunQuickExecResponse {
    let Json(run) = crate::api::quick_execs::run(
        axum::extract::State(state.clone()),
        axum::extract::Path(id.to_string()),
        None,
        Json(RunQuickExecRequest {
            variables: Default::default(),
            launch: None,
        }),
    )
    .await;
    run.data.expect("a run response")
}

/// KT-2212 (owner, 3 December 2026) — a level approves an agent's Quick Exec
/// line only because it runs under the vault sandbox. With none active (the
/// setting is off, or the host has none), the line waits for a human as under
/// Standard, and nothing is journalled as the level's.
#[test]
fn under_trusted_without_a_vault_sandbox_an_agent_line_waits() {
    crate::core::test_mode::in_own_process_async(
        module_path!(),
        "under_trusted_without_a_vault_sandbox_an_agent_line_waits",
        || async {
            for unprotected in ["no sandbox on this host", "setting off"] {
                let state = state();
                set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
                if unprotected == "setting off" {
                    crate::core::trust_sandbox::set_protect_vault(false);
                } else {
                    crate::core::trust_sandbox::set_test_unavailable(Some(unprotected));
                }
                let created = crate::api::quick_execs::create_as_in(
                    state.clone(),
                    static_agent_line(),
                    true,
                    room("r"),
                )
                .await
                .0
                .data;
                crate::core::trust_sandbox::set_test_unavailable(None);
                crate::core::trust_sandbox::set_protect_vault(true);
                let created = created.expect("saved");
                assert_eq!(created.approved_by_trust, None, "{unprotected}");
                assert_eq!(created.unmodelled_args_approved, None, "{unprotected}");
                assert!(
                    grants_logged(&state, TrustApproval::QuickExecLine)
                        .await
                        .is_empty(),
                    "{unprotected}"
                );
                let waiting = crate::core::inline_code::saved_quick_exec_waiting(
                    &stored_quick_exec(&state, &created.id).await,
                );
                assert!(waiting.is_some(), "{unprotected}: the line waits");
            }
        },
    );
}

/// KT-2212 — a line a level approved while a sandbox was active is refused at
/// run time once none is: on `/run` (and so `qe_run`, page and discussion
/// actions), the pending list and the shared rule every other path calls.
#[test]
fn a_level_approved_agent_line_is_refused_at_run_time_once_the_sandbox_is_gone() {
    crate::core::test_mode::in_own_process_async(
        module_path!(),
        "a_level_approved_agent_line_is_refused_at_run_time_once_the_sandbox_is_gone",
        || async {
            let state = state();
            home(&state, &["r"]).await;
            set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
            let created = crate::api::quick_execs::create_as_in(
                state.clone(),
                at_home(static_agent_line()),
                true,
                room("r"),
            )
            .await
            .0
            .data
            .unwrap();
            assert_eq!(created.approved_by_trust, Some(true));
            let stored = stored_quick_exec(&state, &created.id).await;
            assert!(crate::core::inline_code::saved_quick_exec_waiting(&stored).is_none());

            crate::core::trust_sandbox::set_test_unavailable(Some("bwrap was uninstalled"));
            let waiting = crate::core::inline_code::saved_quick_exec_waiting(&stored);
            let run = run_saved(&state, &created.id).await;
            let Json(pending) =
                crate::api::quick_execs::pending_approvals(axum::extract::State(state.clone()))
                    .await;
            crate::core::trust_sandbox::set_test_unavailable(None);

            let (_, message) = waiting.expect("waits without a sandbox");
            assert!(message.contains("vault sandbox"), "{message}");
            assert!(message.contains("bwrap was uninstalled"), "{message}");
            assert!(!run.success);
            assert_eq!(run.exit_code, None, "the program never started");
            assert!(
                run.error
                    .as_deref()
                    .is_some_and(|error| error.contains("needs activation")),
                "{:?}",
                run.error
            );
            assert!(pending.data.unwrap().iter().any(|p| p.id == created.id));
        },
    );
}

/// KT-2212 (C4) — the real path: the row a Trusted save stores is turned by
/// the run into a step the vault sandbox wraps; a human's line is not.
#[tokio::test]
#[serial_test::serial]
async fn under_trusted_the_stored_agent_line_runs_as_a_step_the_sandbox_wraps() {
    let state = state();
    home(&state, &["r"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let by_agent = crate::api::quick_execs::create_as_in(
        state.clone(),
        at_home(static_agent_line()),
        true,
        room("r"),
    )
    .await
    .0
    .data
    .unwrap();
    let by_human = crate::api::quick_execs::create_as_in(
        state.clone(),
        static_agent_line(),
        false,
        TrustOrigin::default(),
    )
    .await
    .0
    .data
    .unwrap();
    for (item, wrapped) in [(by_agent, true), (by_human, false)] {
        let stored = stored_quick_exec(&state, &item.id).await;
        let step = crate::api::quick_execs::run_step(&stored);
        let (program, launch) =
            crate::workflows::exec_step::confined_for_level(&step, &stored.command, &stored.args)
                .unwrap();
        assert_eq!(program != "cat", wrapped, "{program} {launch:?}");
        assert_eq!(launch.last(), stored.args.last());
    }
}

/// The `PUT /api/quick-execs/{id}` a human's form sends, through the handler,
/// with no strong-confirmation code: the form sends every field, and the
/// approval it pre-ticked from `unmodelled_args_approved`.
async fn human_form_put(
    state: &AppState,
    item: &QuickExec,
    edit: impl FnOnce(&mut CreateQuickExecRequest),
) -> (axum::http::StatusCode, serde_json::Value) {
    use axum::extract::FromRequestParts;
    let mut request = CreateQuickExecRequest {
        name: item.name.clone(),
        icon: Some(item.icon.clone()),
        description: item.description.clone(),
        project_id: item.project_id.clone(),
        command: item.command.clone(),
        args: item.args.clone(),
        timeout_secs: Some(item.timeout_secs),
        output_format: item.output_format,
        variables: item.variables.clone(),
        unmodelled_args_approved: item.unmodelled_args_approved.filter(|approved| *approved),
        read: Some(crate::models::QuickExecRead::of(item)),
    };
    edit(&mut request);
    let (mut parts, ()) = axum::http::Request::builder()
        .method("PUT")
        .uri(format!("/api/quick-execs/{}", item.id))
        .body(())
        .unwrap()
        .into_parts();
    let strong = crate::api::strong_confirm::Strong::from_request_parts(&mut parts, &())
        .await
        .unwrap();
    let response = crate::api::quick_execs::update(
        axum::extract::State(state.clone()),
        axum::extract::Path(item.id.clone()),
        None,
        None,
        strong,
        Json(request),
    )
    .await;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (
        status,
        serde_json::from_slice(&body).unwrap_or(serde_json::Value::Null),
    )
}

/// KT-2212 (round 3, B-1) — a human's form save of a line a level approved,
/// running exactly what the level approved (a rename), keeps the level's mark:
/// no proof is asked, the line stays under the vault sandbox, and lowering the
/// level still takes it back. It never becomes a human activation, which only
/// `/activate` or a save carrying the strong proof gives: with an
/// authenticator enrolled, a form save that changes what runs and keeps the box
/// ticked is refused without the code, and the row is untouched.
#[tokio::test]
#[serial_test::serial]
async fn a_human_form_save_keeps_a_level_approval_as_the_levels_under_the_sandbox() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    home(&state, &["r"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let created = crate::api::quick_execs::create_as_in(
        state.clone(),
        at_home(static_agent_line()),
        true,
        room("r"),
    )
    .await
    .0
    .data
    .unwrap();
    assert_eq!(created.approved_by_trust, Some(true));
    assert_eq!(created.unmodelled_args_approved, Some(true));

    // The rename the agent asked for, saved from the form with no code.
    let (status, renamed) =
        human_form_put(&state, &created, |form| form.name = "Renamed".into()).await;
    assert_eq!(status, axum::http::StatusCode::OK, "{renamed}");
    assert_eq!(renamed["success"], true, "{renamed}");
    let stored = stored_quick_exec(&state, &created.id).await;
    assert_eq!(stored.name, "Renamed");
    assert_eq!(stored.approved_by_trust, Some(true), "still the level's");
    assert_eq!(stored.unmodelled_args_approved, Some(true));
    assert_eq!(stored.agent_written, Some(true));
    // The run is confined: the stored row becomes a wrapped step.
    let step = crate::api::quick_execs::run_step(&stored);
    let (program, launch) =
        crate::workflows::exec_step::confined_quick_exec_line(&step, &stored.command, &stored.args)
            .unwrap();
    assert_ne!(program, "cat", "{launch:?}");
    assert_eq!(launch.last(), stored.args.last());

    // A form save that changes what runs, box still ticked, is a human's
    // approval: without the code it is refused and the row is untouched.
    let (status, changed) =
        human_form_put(&state, &stored, |form| form.timeout_secs = Some(30)).await;
    assert_ne!(changed["success"], true, "{status} {changed}");
    let untouched = stored_quick_exec(&state, &created.id).await;
    assert_eq!(untouched.timeout_secs, stored.timeout_secs);
    assert_eq!(untouched.approved_by_trust, Some(true));

    // Lowering the level still takes the kept approval back.
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;
    let lowered = stored_quick_exec(&state, &created.id).await;
    assert_eq!(lowered.approved_by_trust, None);
    assert_eq!(lowered.unmodelled_args_approved, None);
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&lowered).is_some());
    drop(enrolled);
}

/// An agent's save of `item` with `edit` applied (KT-2212 round 4 helpers).
async fn agent_edit(
    state: &AppState,
    item: &QuickExec,
    edit: impl FnOnce(&mut CreateQuickExecRequest),
) -> QuickExec {
    let mut request = quick_exec(&item.command, &[]);
    request.name = item.name.clone();
    request.project_id = item.project_id.clone();
    request.variables = item.variables.clone();
    request.args = item.args.clone();
    request.timeout_secs = Some(item.timeout_secs);
    edit(&mut request);
    let saved = crate::api::quick_execs::update_as_in(
        state.clone(),
        item.id.clone(),
        request,
        true,
        room("r"),
    )
    .await
    .0;
    saved.data.unwrap_or_else(|| panic!("{:?}", saved.error))
}

/// No row an agent wrote is ever a human's approval nor a human's line unless
/// a human activated it: the invariant every round-4 variant checks.
fn still_the_agents(stored: &QuickExec) {
    assert_eq!(stored.agent_written, Some(true), "{stored:?}");
    let human_approved =
        stored.unmodelled_args_approved == Some(true) && stored.approved_by_trust != Some(true);
    assert!(!human_approved, "never a human approval: {stored:?}");
}

/// KT-2212 (round 4, variant 1) — no authenticator. The human's form holds the
/// agent's level-approved line; the agent changes its timeout (the level
/// approves it again); the human renames the line in the stale form, which
/// echoes the approval it showed with the old timeout. The save is refused as
/// changed meanwhile: the row stays the agent's, level-approved, confined.
#[tokio::test]
#[serial_test::serial]
async fn a_stale_form_save_after_an_agent_edit_is_refused_and_never_approves() {
    let state = state();
    home(&state, &["r"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let created = crate::api::quick_execs::create_as_in(
        state.clone(),
        at_home(static_agent_line()),
        true,
        room("r"),
    )
    .await
    .0
    .data
    .unwrap();
    let form = stored_quick_exec(&state, &created.id).await;
    let edited = agent_edit(&state, &form, |line| line.timeout_secs = Some(61)).await;
    assert_eq!(edited.approved_by_trust, Some(true));

    let (_, body) = human_form_put(&state, &form, |save| save.name = "Renamed".into()).await;
    assert_eq!(body["success"], false, "{body}");
    assert_eq!(
        body["error"],
        crate::api::quick_execs::CHANGED_MEANWHILE,
        "{body}"
    );
    // The screen reloads on this code, never on the message (round 5).
    assert_eq!(body["error_code"], "changed_meanwhile", "{body}");
    let stored = stored_quick_exec(&state, &created.id).await;
    assert_eq!(stored.name, created.name);
    assert_eq!(stored.timeout_secs, 61);
    assert_eq!(stored.approved_by_trust, Some(true), "still the level's");
    still_the_agents(&stored);

    // A form that omits what it read cannot approve the changed execution.
    let (_, blind) = human_form_put(&state, &form, |save| {
        save.read = None;
        save.name = "Renamed".into();
    })
    .await;
    assert_eq!(
        blind["error"],
        crate::api::quick_execs::READ_UNKNOWN,
        "{blind}"
    );
    still_the_agents(&stored_quick_exec(&state, &created.id).await);
}

/// KT-2212 (round 4, variant 1 without an agent) — the owner lowers the level
/// while the form is open, then renames: the withdrawal changed the row's
/// approvals without a save, and the stale form is refused. A fresh form shows
/// the box unticked; its rename leaves the line the agent's, waiting.
#[tokio::test]
#[serial_test::serial]
async fn a_stale_form_save_after_a_level_withdrawal_is_refused() {
    let state = state();
    home(&state, &["r"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let created = crate::api::quick_execs::create_as_in(
        state.clone(),
        at_home(static_agent_line()),
        true,
        room("r"),
    )
    .await
    .0
    .data
    .unwrap();
    let form = stored_quick_exec(&state, &created.id).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;

    let (_, body) = human_form_put(&state, &form, |save| save.name = "Renamed".into()).await;
    assert_eq!(
        body["error"],
        crate::api::quick_execs::CHANGED_MEANWHILE,
        "{body}"
    );
    let stored = stored_quick_exec(&state, &created.id).await;
    still_the_agents(&stored);
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&stored).is_some());

    let (_, fresh) = human_form_put(&state, &stored, |save| {
        save.name = "Renamed".into();
        save.unmodelled_args_approved = None;
    })
    .await;
    assert_eq!(fresh["success"], true, "{fresh}");
    let renamed = stored_quick_exec(&state, &created.id).await;
    assert_eq!(renamed.name, "Renamed");
    still_the_agents(&renamed);
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&renamed).is_some());
}

/// KT-2212 (round 4, variant 2) — the agent's static code L1 waits; the human
/// opens its form (box unticked); the agent changes it to L2; the human
/// renames L1 in the stale form. Refused as changed meanwhile, and even a
/// form that says nothing of what it read leaves the line the agent's and
/// waiting: a human's save never makes an agent's line the human's.
#[tokio::test]
#[serial_test::serial]
async fn a_stale_unticked_form_save_never_makes_an_agent_line_the_humans() {
    let state = state();
    let created =
        crate::api::quick_execs::create_as_in(state.clone(), static_agent_line(), true, room("r"))
            .await
            .0
            .data
            .unwrap();
    let form = stored_quick_exec(&state, &created.id).await;
    agent_edit(&state, &form, |line| {
        line.args = vec!["/data/recovery.key".into()]
    })
    .await;

    let (_, body) = human_form_put(&state, &form, |save| save.name = "Renamed".into()).await;
    assert_eq!(
        body["error"],
        crate::api::quick_execs::CHANGED_MEANWHILE,
        "{body}"
    );
    let stored = stored_quick_exec(&state, &created.id).await;
    assert_eq!(stored.args, vec!["/data/recovery.key".to_string()]);
    still_the_agents(&stored);
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&stored).is_some());

    let (_, blind) = human_form_put(&state, &form, |save| {
        save.read = None;
        save.name = "Renamed".into();
    })
    .await;
    assert_eq!(blind["success"], true, "{blind}");
    let rewritten = stored_quick_exec(&state, &created.id).await;
    assert_eq!(rewritten.args, form.args);
    still_the_agents(&rewritten);
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&rewritten).is_some());
}

/// KT-2212 (round 4, variant 3) — the proof decision and the write use one
/// read: an update computed from a row an agent changed before the write (the
/// window between them) is refused, never stored as a human's approval.
#[tokio::test]
#[serial_test::serial]
async fn a_human_approval_computed_from_a_row_an_agent_changed_is_refused() {
    let state = state();
    let created =
        crate::api::quick_execs::create_as_in(state.clone(), static_agent_line(), true, room("r"))
            .await
            .0
            .data
            .unwrap();
    let read = stored_quick_exec(&state, &created.id).await;
    agent_edit(&state, &read, |line| {
        line.args = vec!["/data/recovery.key".into()]
    })
    .await;

    let mut approve = quick_exec(&read.command, &[]);
    approve.name = read.name.clone();
    approve.args = read.args.clone();
    approve.timeout_secs = Some(read.timeout_secs);
    approve.unmodelled_args_approved = Some(true);
    approve.read = Some(crate::models::QuickExecRead::of(&read));
    // The proof channel a human's HTTP save carries (nothing enrolled: it
    // passes), so the save reaches the write and its check of the read.
    let (mut parts, ()) = axum::http::Request::builder()
        .method("PUT")
        .uri(format!("/api/quick-execs/{}", read.id))
        .body(())
        .unwrap()
        .into_parts();
    let strong = <crate::api::strong_confirm::Strong as axum::extract::FromRequestParts<()>>::from_request_parts(&mut parts, &())
        .await
        .unwrap();
    let refused = crate::api::quick_execs::update_from_read(
        state.clone(),
        read,
        approve,
        None,
        TrustOrigin::default(),
        Some(&strong),
    )
    .await
    .unwrap_or_else(|_| panic!("no proof asked: nothing enrolled"))
    .0;
    assert_eq!(
        refused.error.as_deref(),
        Some(crate::api::quick_execs::CHANGED_MEANWHILE)
    );
    let stored = stored_quick_exec(&state, &created.id).await;
    assert_eq!(stored.args, vec!["/data/recovery.key".to_string()]);
    still_the_agents(&stored);
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&stored).is_some());
}

/// KT-2212 (round 4, A) — the human fixes a typo in an agent's line, box
/// unticked: the line is still the agent's and waits for an activation. Only
/// the box shown and ticked (with the proof when enrolled) activates it, and
/// it stays the agent's code.
#[tokio::test]
#[serial_test::serial]
async fn a_human_edit_of_an_agent_line_keeps_it_the_agents_and_waiting() {
    let state = state();
    let created =
        crate::api::quick_execs::create_as_in(state.clone(), static_agent_line(), true, room("r"))
            .await
            .0
            .data
            .unwrap();
    let (_, body) = human_form_put(&state, &created, |save| {
        save.args = vec!["/data/encryption_key.txt".into()];
    })
    .await;
    assert_eq!(body["success"], true, "{body}");
    let fixed = stored_quick_exec(&state, &created.id).await;
    assert_eq!(fixed.args, vec!["/data/encryption_key.txt".to_string()]);
    still_the_agents(&fixed);
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&fixed).is_some());

    let (_, ticked) = human_form_put(&state, &fixed, |save| {
        save.unmodelled_args_approved = Some(true)
    })
    .await;
    assert_eq!(ticked["success"], true, "{ticked}");
    let activated = stored_quick_exec(&state, &created.id).await;
    assert_eq!(activated.unmodelled_args_approved, Some(true));
    assert_eq!(
        activated.agent_written,
        Some(true),
        "still the agent's code"
    );
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&activated).is_none());
}

/// KT-2212 (C4) — under Trusted, an agent's edit goes through the level's
/// grant (`grant_and_write`), and the workflows that use the Quick Exec are
/// disabled in that very transaction, with the reason recorded.
#[tokio::test]
#[serial_test::serial]
async fn under_trusted_an_agent_edit_disables_the_workflows_in_the_grant_transaction() {
    let state = state();
    home(&state, &["r"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let human = crate::api::quick_execs::create_as_in(
        state.clone(),
        at_home(quick_exec("aws", &["s3", "ls"])),
        false,
        TrustOrigin::default(),
    )
    .await
    .0
    .data
    .unwrap();
    let qe = human.id.clone();
    state
        .db
        .with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            let steps = serde_json::json!([{
                "name": "collect", "step_type": {"type": "CollectApiData"},
                "collect_api_data": {"sources": [{"alias": "x", "quick_exec_id": qe}]}
            }]);
            conn.execute(
                "INSERT INTO workflows(id, name, trigger_json, steps_json, enabled, \
                 created_at, updated_at) VALUES ('wf-user', 'wf-user', \
                 '{\"type\":\"Manual\"}', ?1, 1, ?2, ?2)",
                rusqlite::params![steps.to_string(), now],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let edited = crate::api::quick_execs::update_as_by(
        state.clone(),
        human.id.clone(),
        at_home(quick_exec("aws", &["s3", "ls", "--recursive"])),
        Some("agent-7".into()),
        room("r"),
    )
    .await
    .0;
    let edited = edited.data.unwrap_or_else(|| panic!("{:?}", edited.error));
    assert_eq!(edited.agent_written, Some(true));
    assert_eq!(
        edited.approved_by_trust,
        Some(true),
        "the level approved it"
    );
    assert_eq!(
        grants_logged(&state, TrustApproval::QuickExecLine)
            .await
            .len(),
        1
    );
    let (enabled, disabled) = state
        .db
        .with_conn(|conn| {
            let enabled: bool = conn.query_row(
                "SELECT enabled FROM workflows WHERE id = 'wf-user'",
                [],
                |row| row.get(0),
            )?;
            Ok((enabled, crate::db::workflows::list_auto_disabled(conn)?))
        })
        .await
        .unwrap();
    assert!(!enabled, "the workflow that runs it is disabled");
    assert!(disabled.iter().any(|record| record.id == "wf-user"
        && record.reason == AutoDisableReason::DependencyEditedByAgent));
}

/// KT-2212 (C7) — an update computed from a row that changed before its write
/// (a human's activation or a level's withdrawal in between) is refused rather
/// than writing the stale approval back.
#[tokio::test]
async fn an_update_computed_from_a_stale_row_is_refused() {
    let state = state();
    let created =
        crate::api::quick_execs::create_as_in(state.clone(), static_agent_line(), true, room("r"))
            .await
            .0
            .data
            .unwrap();
    let read = stored_quick_exec(&state, &created.id).await;
    // A human activates the line after the agent's update read it.
    let id = created.id.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE quick_execs SET unmodelled_args_approved = 1, updated_at = ?2 WHERE id = ?1",
                rusqlite::params![id, chrono::Utc::now().to_rfc3339()],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let mut stale = read.clone();
    stale.description = "agent's note".into();
    let refused = crate::api::quick_execs::store_quick_exec_by(
        &state,
        &stale,
        false,
        None,
        Some("agent".into()),
        Some(read),
        None,
    )
    .await;
    assert_eq!(
        refused,
        Err(crate::api::quick_execs::CHANGED_MEANWHILE.to_string())
    );
    assert_eq!(
        stored_quick_exec(&state, &created.id)
            .await
            .unmodelled_args_approved,
        Some(true),
        "the human's activation stands"
    );
}

#[test]
fn trusted_opens_docker_and_full_drops_the_sandbox_and_nothing_narrows() {
    use crate::api::orchestration::widened_by_trust;
    use ValidationsAccess::{Docker, Full, Sandbox};
    let cases = [
        (Sandbox, TrustLevel::Standard, Sandbox, None),
        (
            Sandbox,
            TrustLevel::Trusted,
            Docker,
            Some(TrustApproval::ValidationsDocker),
        ),
        (
            Sandbox,
            TrustLevel::Full,
            Full,
            Some(TrustApproval::ValidationsUnconfined),
        ),
        (Docker, TrustLevel::Trusted, Docker, None),
        (
            Docker,
            TrustLevel::Full,
            Full,
            Some(TrustApproval::ValidationsUnconfined),
        ),
        (Full, TrustLevel::Standard, Full, None),
        (Full, TrustLevel::Full, Full, None),
    ];
    for (access, level, expected, approval) in cases {
        assert_eq!(
            widened_by_trust(access, level),
            (expected, approval),
            "{access:?} under {level:?}"
        );
    }
}

// ── The human routes ─────────────────────────────────────────────────────

use crate::api::trust::Confirm;
use crate::core::trust_proof::Channel;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use serial_test::serial;

fn set(level: TrustLevel, acknowledged_risks: bool, proof: Option<&str>) -> Json<SetTrustRequest> {
    Json(SetTrustRequest {
        level,
        acknowledged_risks,
        acknowledged_vault_unprotected: false,
        proof: proof.map(str::to_owned),
    })
}

/// A request that acknowledges the missing vault protection as well.
fn set_unprotected(level: TrustLevel, proof: Option<&str>) -> Json<SetTrustRequest> {
    Json(SetTrustRequest {
        level,
        acknowledged_risks: true,
        acknowledged_vault_unprotected: true,
        proof: proof.map(str::to_owned),
    })
}

fn bridge() -> Confirm {
    Confirm::on(Channel::Bridge)
}

/// An instance with an authenticator enrolled in a data directory of its own.
struct Enrolled {
    state: AppState,
    seed: Vec<u8>,
    recovery: Vec<String>,
    dir: tempfile::TempDir,
}

impl Enrolled {
    /// The code of the step after the one that confirmed the enrolment.
    fn next_code(&self) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        crate::core::totp::code_at(&self.seed, crate::core::totp::step_of(now) + 1)
    }
}

fn unenrolled() -> (AppState, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    crate::core::child_env::set_var("KRONN_DATA_DIR", dir.path());
    let state = state();
    let secret = crate::core::crypto::generate_secret();
    state.config.try_write().unwrap().encryption_secret = Some(secret);
    (state, dir)
}

/// The human-admin secret of the test instance: the file's content, the root of
/// trust of the first enrolment.
async fn admin_secret(state: &AppState) -> String {
    state
        .db
        .with_conn(|conn| {
            Ok(
                crate::db::human_credentials::create_admin_secret(conn, "test")?
                    .expose()
                    .to_owned(),
            )
        })
        .await
        .unwrap()
}

fn enrolled() -> Enrolled {
    let (state, dir) = unenrolled();
    let key = crate::core::crypto::parse_secret(
        state
            .config
            .try_read()
            .unwrap()
            .encryption_secret
            .as_deref()
            .unwrap(),
    )
    .unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let enrolment =
        crate::core::trust_proof::begin_enrolment(dir.path(), &key, "me", now, false).unwrap();
    let seed = crate::core::totp::base32_decode(&enrolment.secret).unwrap();
    let code = crate::core::totp::code_at(&seed, crate::core::totp::step_of(now));
    let recovery =
        crate::core::trust_proof::confirm_enrolment(dir.path(), &key, &code, now).unwrap();
    Enrolled {
        state,
        seed,
        recovery,
        dir,
    }
}

#[tokio::test]
#[serial]
async fn raising_a_level_needs_the_risk_panel_confirmation_on_the_server_too() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    for level in [TrustLevel::Trusted, TrustLevel::Full] {
        let (status, Json(refused)) = crate::api::trust::put_instance(
            State(state.clone()),
            Confirm::default(),
            set(level, false, Some(&enrolled.recovery[0])),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(!refused.success);
    }
    let level = state
        .db
        .with_conn(crate::db::trust::instance_level)
        .await
        .unwrap();
    assert_eq!(level, TrustLevel::Standard, "nothing was stored");

    let (status, Json(granted)) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Full, true, Some(&enrolled.next_code())),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", granted.error);
    assert_eq!(granted.data.unwrap().effective.level, TrustLevel::Full);

    // Lowering or revoking never asks: no panel confirmation, no proof.
    let (status, Json(lowered)) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", lowered.error);
    assert_eq!(lowered.data.unwrap().effective.level, TrustLevel::Trusted);
    let (status, Json(revoked)) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Standard, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(revoked.data.unwrap().effective.level, TrustLevel::Standard);
}

/// Autoreview 🔴 1: a request without the proof, even from loopback (the tests
/// call the handler as the middleware's "local human" would), changes nothing.
#[tokio::test]
#[serial]
async fn raising_a_level_needs_a_proof_an_agent_cannot_drive_through_the_ui() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    for proof in [None, Some("000000"), Some("not a code")] {
        let (status, Json(refused)) = crate::api::trust::put_instance(
            State(state.clone()),
            Confirm::default(),
            set(TrustLevel::Full, true, proof),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{proof:?}");
        assert!(!refused.success);
    }
    let level = state
        .db
        .with_conn(crate::db::trust::instance_level)
        .await
        .unwrap();
    assert_eq!(level, TrustLevel::Standard);

    // The code that confirmed the enrolment is spent: replaying it is refused.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let replay = crate::core::totp::code_at(&enrolled.seed, crate::core::totp::step_of(now));
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Trusted, true, Some(&replay)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // A recovery code works once.
    let recovery = &enrolled.recovery[0];
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Trusted, true, Some(recovery)),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let _ = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Standard, false, None),
    )
    .await;
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Trusted, true, Some(recovery)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "a used recovery code");
}

// KT-2103, decision 7 — with no authenticator enrolled, the explicit
// confirmation alone raises a level, and the journal says no code was asked.
#[tokio::test]
#[serial]
async fn without_an_enrolment_the_confirmation_alone_raises_a_level() {
    let (state, _dir) = unenrolled();
    // No confirmation: refused, nothing stored.
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Full, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(instance_level(&state).await, TrustLevel::Standard);
    // An agent's bridge call has no code to give: refused, and says where to enrol.
    let (status, Json(refused)) = crate::api::trust::put_instance(
        State(state.clone()),
        bridge(),
        set_unprotected(TrustLevel::Full, Some("123456")),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(refused.error.unwrap().contains("Settings"));
    assert_eq!(instance_level(&state).await, TrustLevel::Standard);
    // The confirmation, no code: raised.
    let (status, Json(raised)) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::on(Channel::Ui),
        set_unprotected(TrustLevel::Full, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", raised.error);
    assert_eq!(instance_level(&state).await, TrustLevel::Full);
    assert!(
        audit(&state).await.iter().any(|line| line.event == "proof"
            && line.detail.contains("no authenticator enrolled")
            && line.subject.contains("PUT /api/trust/instance")),
        "the journal names the raise made on the confirmation alone"
    );
}

// Decision 7 holds only while nothing is enrolled: once an authenticator is,
// the confirmation alone no longer raises.
#[tokio::test]
#[serial]
async fn with_an_enrolment_the_confirmation_alone_does_not_raise() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::on(Channel::Ui),
        set_unprotected(TrustLevel::Full, None),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(instance_level(&state).await, TrustLevel::Standard);
}

#[tokio::test]
#[serial]
async fn five_wrong_codes_lock_the_raise_for_sixty_seconds() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    for _ in 0..5 {
        let _ = crate::api::trust::put_instance(
            State(state.clone()),
            Confirm::default(),
            set(TrustLevel::Full, true, Some("000000")),
        )
        .await;
    }
    let (status, Json(locked)) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Full, true, Some(&enrolled.next_code())),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(locked.error_code.as_deref(), Some("confirmation_locked"));
    assert!(locked.error.unwrap().contains("locked"));
}

async fn audit(state: &AppState) -> Vec<crate::models::TrustAuditEntry> {
    state
        .db
        .with_conn(|conn| crate::db::trust::audit_entries(conn, 200))
        .await
        .unwrap()
}

async fn instance_level(state: &AppState) -> TrustLevel {
    state
        .db
        .with_conn(crate::db::trust::instance_level)
        .await
        .unwrap()
}

/// "The code is the proof, whatever the channel": a bridge token with no valid
/// code changes nothing, on any trust route.
#[tokio::test]
#[serial]
async fn a_bridge_call_without_a_valid_code_changes_nothing() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    for proof in [None, Some("000000"), Some("not a code")] {
        let (status, _) = crate::api::trust::put_instance(
            State(state.clone()),
            bridge(),
            set(TrustLevel::Full, true, proof),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{proof:?}");
    }
    // Even lowering and following the instance again present a code on this channel.
    let (status, _) = crate::api::trust::put_room(
        State(state.clone()),
        bridge(),
        Path("r".into()),
        set(TrustLevel::Standard, false, None),
    )
    .await;
    assert_ne!(status, StatusCode::OK);
    let (status, _) = crate::api::trust::delete_room(
        State(state.clone()),
        bridge(),
        Path("r".into()),
        Default::default(),
    )
    .await;
    assert_ne!(status, StatusCode::OK);
    let (status, _) = crate::api::trust::disable_proof(
        State(state.clone()),
        bridge(),
        Json(TrustProofRequest {
            proof: Some("000000".into()),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(instance_level(&state).await, TrustLevel::Standard);
    // The enrolment is still there, and no real recovery code was spent.
    let status = crate::core::trust_proof::status(enrolled.dir.path(), 0).unwrap();
    assert!(status.enrolled);
    assert_eq!(
        status.recovery_codes_left,
        crate::core::trust_proof::RECOVERY_CODES
    );
}

/// The routes that hand back the authenticator seed or recovery codes never
/// answer a bridge token, code or not: the reply would reach a model.
#[tokio::test]
#[serial]
async fn the_seed_and_the_recovery_codes_are_never_handed_to_a_bridge_token() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let (status, _) = crate::api::trust::enroll_proof(
        State(state.clone()),
        bridge(),
        Json(TrustProofRequest {
            proof: Some(enrolled.recovery[0].clone()),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = crate::api::trust::renew_recovery_codes(
        State(state.clone()),
        bridge(),
        Json(TrustProofRequest {
            proof: Some(enrolled.recovery[0].clone()),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = crate::api::trust::confirm_proof(
        State(state.clone()),
        bridge(),
        Json(ConfirmTrustProofRequest {
            code: "000000".into(),
            admin_secret: None,
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        crate::core::trust_proof::status(enrolled.dir.path(), 0)
            .unwrap()
            .recovery_codes_left,
        crate::core::trust_proof::RECOVERY_CODES,
        "the refusals spent nothing"
    );
}

/// The owner may give the code to an agent: a bridge call carrying a valid code
/// is accepted for that one action, journalled with its channel, and the code
/// is spent on that route and object only.
#[tokio::test]
#[serial]
async fn a_bridge_call_carrying_a_valid_code_is_accepted_once_for_one_route_and_object() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let code = enrolled.next_code();
    let (status, Json(granted)) = crate::api::trust::put_instance(
        State(state.clone()),
        bridge(),
        set(TrustLevel::Trusted, true, Some(&code)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", granted.error);
    assert_eq!(instance_level(&state).await, TrustLevel::Trusted);

    // The code is bound to the call that spent it, and recorded.
    assert_eq!(
        crate::core::trust_proof::last_use(enrolled.dir.path()).unwrap(),
        Some(crate::core::trust_proof::Binding {
            channel: Channel::Bridge,
            route: "PUT /api/trust/instance".into(),
            object: "instance".into(),
        })
    );
    // Journalled with the channel, route and object; the code itself is not stored.
    let entries = audit(&state).await;
    let spent = entries
        .iter()
        .find(|entry| entry.event == "proof")
        .expect("the use of the code is journalled");
    assert!(
        spent.subject.contains("PUT /api/trust/instance"),
        "{spent:?}"
    );
    assert!(spent.subject.contains("instance"), "{spent:?}");
    assert!(spent.detail.contains("bridge channel"), "{spent:?}");
    assert!(
        entries
            .iter()
            .all(|entry| !entry.subject.contains(&code) && !entry.detail.contains(&code)),
        "the code is never journalled"
    );

    // The same code on another route and object is a replay: refused.
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        bridge(),
        set(TrustLevel::Full, true, Some(&code)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = crate::api::trust::disable_proof(
        State(state.clone()),
        bridge(),
        Json(TrustProofRequest {
            proof: Some(code),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(instance_level(&state).await, TrustLevel::Trusted);
    let refused = audit(&state)
        .await
        .into_iter()
        .filter(|entry| entry.event == "proof_refused")
        .count();
    assert_eq!(refused, 2, "each replay is journalled as a refusal");

    // A bridge call may lower too, with a code (a recovery code works).
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        bridge(),
        set(TrustLevel::Standard, false, Some(&enrolled.recovery[0])),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(instance_level(&state).await, TrustLevel::Standard);
}

/// A bridge call carrying a valid code can also disable the confirmation.
#[tokio::test]
#[serial]
async fn a_bridge_call_with_a_valid_code_can_disable_the_confirmation() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let (status, Json(off)) = crate::api::trust::disable_proof(
        State(state.clone()),
        bridge(),
        Json(TrustProofRequest {
            proof: Some(enrolled.next_code()),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", off.error);
    assert!(!off.data.unwrap().enrolled);
}

/// The header carries the code on any channel, and the channel is journalled:
/// a browser request is the UI, anything else is plain HTTP.
#[tokio::test]
#[serial]
async fn the_header_carries_the_code_and_the_channel_is_journalled() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let (status, Json(done)) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::on(Channel::Http).with_header(&enrolled.next_code()),
        set(TrustLevel::Trusted, true, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", done.error);
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::on(Channel::Ui),
        set(TrustLevel::Full, true, Some(&enrolled.recovery[0])),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let channels: Vec<String> = audit(&state)
        .await
        .into_iter()
        .filter(|entry| entry.event == "proof")
        .map(|entry| entry.detail)
        .collect();
    assert!(
        channels.iter().any(|d| d.contains("http channel")),
        "{channels:?}"
    );
    assert!(
        channels.iter().any(|d| d.contains("ui channel")),
        "{channels:?}"
    );

    // The body field wins over the header, and a wrong header is refused.
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::on(Channel::Http).with_header("000000"),
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "lowering needs no code off the bridge"
    );
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::on(Channel::Http).with_header("000000"),
        set(TrustLevel::Full, true, None),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

/// 5 failures lock the confirmation for 60 s, whatever the channel carried them.
#[tokio::test]
#[serial]
async fn failures_on_every_channel_count_toward_the_same_lockout() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let channels = [
        Channel::Ui,
        Channel::Http,
        Channel::Bridge,
        Channel::Http,
        Channel::Bridge,
    ];
    for (index, channel) in channels.into_iter().enumerate() {
        let (status, _) = crate::api::trust::put_instance(
            State(state.clone()),
            Confirm::on(channel),
            set(TrustLevel::Full, true, Some("000000")),
        )
        .await;
        // The fifth wrong code is the one that starts the lockout.
        let last = index + 1 == channels.len();
        assert_eq!(
            status,
            if last {
                StatusCode::TOO_MANY_REQUESTS
            } else {
                StatusCode::FORBIDDEN
            }
        );
    }
    for channel in [Channel::Ui, Channel::Http, Channel::Bridge] {
        let (status, Json(locked)) = crate::api::trust::put_instance(
            State(state.clone()),
            Confirm::on(channel),
            set(TrustLevel::Full, true, Some(&enrolled.next_code())),
        )
        .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{channel:?}");
        assert!(locked.error.unwrap().contains("locked"));
    }
    assert_eq!(instance_level(&state).await, TrustLevel::Standard);
    // Refusals for a lockout are not journalled: a flood cannot fill the journal.
    let refused = audit(&state)
        .await
        .into_iter()
        .filter(|entry| entry.event == "proof_refused")
        .count();
    assert_eq!(refused, 5);
}

/// Dropping an override must not be a way round the proof.
#[tokio::test]
#[serial]
async fn following_a_higher_instance_level_is_not_a_way_round_the_proof() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Standard).await;
    let now = chrono::Utc::now().to_rfc3339();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO discussions(id, title, created_at, updated_at) VALUES ('r', 'r', ?1, ?1)",
                [&now],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (status, Json(refused)) = crate::api::trust::delete_room(
        State(state.clone()),
        Confirm::default(),
        Path("r".into()),
        Default::default(),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{:?}", refused.error);
    let trust = state
        .db
        .with_conn(|conn| crate::db::trust::effective(conn, &room("r")))
        .await
        .unwrap();
    assert_eq!(
        trust.level,
        TrustLevel::Standard,
        "the room kept its override"
    );
}

/// A host with no sandbox does not refuse a level: the raise still needs the
/// proof, and an acknowledgement that names the missing vault protection.
#[test]
fn a_host_without_a_sandbox_allows_a_level_but_the_acknowledgement_names_the_missing_protection() {
    crate::core::test_mode::in_own_process_async(module_path!(), "a_host_without_a_sandbox_allows_a_level_but_the_acknowledgement_names_the_missing_protection", || async {
        let enrolled = enrolled();
        let state = enrolled.state.clone();
        crate::core::trust_sandbox::set_test_unavailable(Some("`bwrap` is not installed"));
        let (status, Json(refused)) = crate::api::trust::put_instance(
            State(state.clone()),
            Confirm::default(),
            set(TrustLevel::Trusted, true, Some(&enrolled.next_code())),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let message = refused.error.unwrap();
        assert!(
            message.contains("Kronn vault protection is unavailable on this machine")
                && message.contains("no sandbox-exec or bubblewrap")
                && message.contains("bwrap")
                && message.contains("acknowledged_vault_unprotected"),
            "{message}"
        );
        // The overview and the control state it too.
        let (_, Json(overview)) = crate::api::trust::overview(State(state.clone())).await;
        let sandbox = overview.data.unwrap().sandbox;
        assert!(!sandbox.available && !sandbox.protected);
        assert!(sandbox.protect_vault);
        assert!(sandbox
            .missing
            .unwrap()
            .contains("Kronn vault protection is unavailable on this machine"));
        assert_eq!(instance_level(&state).await, TrustLevel::Standard);

        // The acknowledgement alone is not enough: the proof is still required, and
        // the refusal above did not spend the code.
        let (status, _) = crate::api::trust::put_instance(
            State(state.clone()),
            Confirm::default(),
            set_unprotected(TrustLevel::Trusted, None),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, Json(granted)) = crate::api::trust::put_instance(
            State(state.clone()),
            Confirm::default(),
            set_unprotected(TrustLevel::Trusted, Some(&enrolled.next_code())),
        )
        .await;
        crate::core::trust_sandbox::set_test_unavailable(None);
        assert_eq!(status, StatusCode::OK, "{:?}", granted.error);
        assert_eq!(instance_level(&state).await, TrustLevel::Trusted);
    });
}

/// "Protect the Kronn vault from agents" off: the same acknowledgement is asked,
/// naming the setting.
#[test]
fn with_the_vault_protection_off_the_raise_names_the_setting() {
    crate::core::test_mode::in_own_process_async(
        module_path!(),
        "with_the_vault_protection_off_the_raise_names_the_setting",
        || async {
            let enrolled = enrolled();
            let state = enrolled.state.clone();
            crate::core::trust_sandbox::set_protect_vault(false);
            let (status, Json(refused)) = crate::api::trust::put_instance(
                State(state.clone()),
                Confirm::default(),
                set(TrustLevel::Full, true, Some(&enrolled.next_code())),
            )
            .await;
            let (_, Json(overview)) = crate::api::trust::overview(State(state.clone())).await;
            let sandbox = overview.data.unwrap().sandbox;
            let (status_ack, _) = crate::api::trust::put_instance(
                State(state.clone()),
                Confirm::default(),
                set_unprotected(TrustLevel::Full, Some(&enrolled.next_code())),
            )
            .await;
            crate::core::trust_sandbox::set_protect_vault(true);
            assert_eq!(status, StatusCode::BAD_REQUEST);
            assert!(refused.error.unwrap().contains("protect_vault_from_agents"));
            assert!(!sandbox.protect_vault && !sandbox.protected);
            assert!(
                sandbox.available,
                "the host could confine; the owner chose not to"
            );
            assert_eq!(status_ack, StatusCode::OK);
            assert_eq!(instance_level(&state).await, TrustLevel::Full);
        },
    );
}

#[tokio::test]
#[serial]
async fn the_proof_view_names_the_admin_secret_file_and_the_data_dir_not_the_secret() {
    let (state, dir) = unenrolled();
    let admin = admin_secret(&state).await;
    let (_, Json(view)) = crate::api::trust::get_proof().await;
    let view = view.data.unwrap();
    assert_eq!(
        view.admin_secret_path,
        dir.path().join("human-admin-secret").display().to_string()
    );
    assert_eq!(
        view.admin_secret_path,
        crate::core::operator_secret::secret_path()
            .unwrap()
            .display()
            .to_string()
    );
    assert_eq!(view.data_dir, dir.path().display().to_string());
    assert_eq!(view.in_docker, crate::core::env::is_docker());
    assert!(!serde_json::to_string(&view).unwrap().contains(&admin));

    let (_, Json(overview)) = crate::api::trust::overview(State(state)).await;
    assert_eq!(overview.data.unwrap().proof, view);
}

#[tokio::test]
#[serial]
async fn the_enrolment_routes_issue_a_seed_confirm_it_and_need_a_proof_to_change_it() {
    let (state, dir) = unenrolled();
    let admin = admin_secret(&state).await;
    let (status, Json(started)) = crate::api::trust::enroll_proof(
        State(state.clone()),
        Confirm::default(),
        Json(TrustProofRequest {
            admin_secret: Some(admin.clone()),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let started = started.data.unwrap();
    assert!(started.uri.starts_with("otpauth://totp/Kronn:"));
    let seed = crate::core::totp::base32_decode(&started.secret).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let code = crate::core::totp::code_at(&seed, crate::core::totp::step_of(now));

    let (status, _) = crate::api::trust::confirm_proof(
        State(state.clone()),
        Confirm::default(),
        Json(ConfirmTrustProofRequest {
            code: "000000".into(),
            admin_secret: Some(admin.clone()),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, Json(codes)) = crate::api::trust::confirm_proof(
        State(state.clone()),
        Confirm::default(),
        Json(ConfirmTrustProofRequest {
            code,
            admin_secret: Some(admin.clone()),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let codes = codes.data.unwrap().codes;
    assert_eq!(codes.len(), 10);

    // Changing or disabling it needs a proof (the admin secret alone is not enough).
    let (status, _) = crate::api::trust::enroll_proof(
        State(state.clone()),
        Confirm::default(),
        Json(TrustProofRequest {
            admin_secret: Some(admin),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = crate::api::trust::disable_proof(
        State(state.clone()),
        Confirm::default(),
        Json(TrustProofRequest {
            proof: None,
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (_, Json(still)) = crate::api::trust::get_proof().await;
    assert!(still.data.unwrap().enrolled);

    let (status, Json(renewed)) = crate::api::trust::renew_recovery_codes(
        State(state.clone()),
        Confirm::default(),
        Json(TrustProofRequest {
            proof: Some(codes[0].clone()),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(renewed.data.unwrap().codes.len(), 10);

    let (status, Json(off)) = crate::api::trust::disable_proof(
        State(state.clone()),
        Confirm::default(),
        Json(TrustProofRequest {
            proof: Some(codes[1].clone()),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, 403u16, "the old recovery codes stopped working");
    assert!(!off.success);
    drop(dir);
}

/// The first enrolment is a trust root: nothing proves the caller yet, so a
/// token-less loopback caller (an agent's `curl`) with no admin secret gets no
/// seed, confirms nothing and reads no recovery code.
#[tokio::test]
#[serial]
async fn the_first_enrolment_needs_the_admin_secret_and_an_agent_without_it_gets_nothing() {
    let (state, dir) = unenrolled();
    let admin = admin_secret(&state).await;
    let enroll = |secret: Option<&str>| {
        let state = state.clone();
        let request = TrustProofRequest {
            admin_secret: secret.map(str::to_owned),
            ..Default::default()
        };
        async move {
            crate::api::trust::enroll_proof(State(state), Confirm::default(), Json(request)).await
        }
    };
    // KT-2334: a secret that was sent but is wrong is not called missing.
    for (refused, code) in [
        (None, "admin_secret_missing"),
        (Some(" "), "admin_secret_missing"),
        (Some("kr-admin-not-the-secret"), "admin_secret_wrong"),
    ] {
        let (status, Json(body)) = enroll(refused).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused:?}");
        assert!(body.data.is_none());
        assert_eq!(body.error_code.as_deref(), Some(code), "{refused:?}");
    }
    assert!(
        !crate::core::trust_proof::status(dir.path(), 0)
            .unwrap()
            .pending,
        "a refused call must not start an enrolment"
    );

    // The owner starts one.
    let (status, Json(started)) = enroll(Some(&admin)).await;
    assert_eq!(status, StatusCode::OK);
    let seed = crate::core::totp::base32_decode(&started.data.unwrap().secret).unwrap();

    // The hijack: an agent replaces the owner's pending seed with its own.
    let (status, _) = enroll(None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Even with the secret, a pending enrolment is not replaced.
    let (status, Json(again)) = enroll(Some(&admin)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{again:?}");
    // A disable cannot clear it either: it needs a proof, and none exists yet.
    let (status, _) = crate::api::trust::disable_proof(
        State(state.clone()),
        Confirm::default(),
        Json(TrustProofRequest::default()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        crate::core::trust_proof::status(dir.path(), 0)
            .unwrap()
            .pending,
        "the owner's pending enrolment survived"
    );

    // An agent that guesses the first code cannot confirm without the secret
    // and so never reaches the recovery codes.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let code = crate::core::totp::code_at(&seed, crate::core::totp::step_of(now));
    for secret in [None, Some("wrong".to_owned())] {
        let (status, Json(body)) = crate::api::trust::confirm_proof(
            State(state.clone()),
            Confirm::default(),
            Json(ConfirmTrustProofRequest {
                code: code.clone(),
                admin_secret: secret,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.data.is_none(), "recovery codes reached a caller");
    }
    let (status, Json(codes)) = crate::api::trust::confirm_proof(
        State(state.clone()),
        Confirm::default(),
        Json(ConfirmTrustProofRequest {
            code,
            admin_secret: Some(admin),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(codes.data.unwrap().codes.len(), 10);
    drop(dir);
}

/// A bridge token never enrols, admin secret or not.
#[tokio::test]
#[serial]
async fn a_bridge_caller_cannot_enrol_even_with_the_admin_secret() {
    let (state, dir) = unenrolled();
    let admin = admin_secret(&state).await;
    let (status, _) = crate::api::trust::enroll_proof(
        State(state.clone()),
        Confirm::on(Channel::Bridge),
        Json(TrustProofRequest {
            admin_secret: Some(admin),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(
        !crate::core::trust_proof::status(dir.path(), 0)
            .unwrap()
            .pending
    );
}

/// The owner cancels their own pending enrolment with the admin secret, at
/// once; an agent (no secret, or a bridge token) cannot.
#[tokio::test]
#[serial]
async fn the_owner_cancels_a_pending_enrolment_with_the_admin_secret() {
    let (state, dir) = unenrolled();
    let admin = admin_secret(&state).await;
    let (status, _) = crate::api::trust::enroll_proof(
        State(state.clone()),
        Confirm::default(),
        Json(TrustProofRequest {
            admin_secret: Some(admin.clone()),
            ..Default::default()
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let pending = || {
        crate::core::trust_proof::status(dir.path(), 0)
            .unwrap()
            .pending
    };
    assert!(pending());

    let cancel = |confirm: Confirm, secret: Option<String>| {
        let state = state.clone();
        async move {
            crate::api::trust::disable_proof(
                State(state),
                confirm,
                Json(TrustProofRequest {
                    admin_secret: secret,
                    ..Default::default()
                }),
            )
            .await
            .0
        }
    };
    for (confirm, secret) in [
        (Confirm::default(), None),
        (
            Confirm::default(),
            Some("kr-admin-not-the-secret".to_owned()),
        ),
        (Confirm::on(Channel::Bridge), Some(admin.clone())),
    ] {
        assert_eq!(cancel(confirm, secret.clone()).await, StatusCode::FORBIDDEN);
        assert!(pending(), "a refused cancel cleared the owner's enrolment");
    }

    assert_eq!(
        cancel(Confirm::default(), Some(admin)).await,
        StatusCode::OK
    );
    assert!(!pending());
}

/// The failure that starts a lockout writes an alert line to the journal.
#[tokio::test]
#[serial]
async fn a_lockout_writes_an_alert_to_the_journal() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    for _ in 0..crate::core::trust_proof::MAX_FAILURES {
        let (_, _) = crate::api::trust::put_instance(
            State(state.clone()),
            Confirm::default(),
            set(TrustLevel::Trusted, true, Some("000000")),
        )
        .await;
    }
    let entries = state
        .db
        .with_read_conn(|conn| crate::db::trust::audit_entries(conn, 50))
        .await
        .unwrap();
    let alerts: Vec<_> = entries
        .iter()
        .filter(|entry| entry.detail.contains("ALERT"))
        .collect();
    assert_eq!(alerts.len(), 1, "{entries:?}");
    assert_eq!(alerts[0].event, "proof_refused");
    assert!(alerts[0].detail.contains("locked for 60 s"));
    // The screen reads the facts, not the detail: they carry the alert too.
    assert_eq!(alerts[0].proof_kind, Some(TrustProofKind::Code));
    assert_eq!(alerts[0].proof_refusal, Some(TrustProofRefusal::Locked));
    assert_eq!(alerts[0].locked_secs, Some(60));
    let wrong: Vec<_> = entries
        .iter()
        .filter(|entry| entry.event == "proof_refused" && !entry.detail.contains("ALERT"))
        .collect();
    assert_eq!(
        wrong.len(),
        crate::core::trust_proof::MAX_FAILURES as usize - 1
    );
    assert!(wrong
        .iter()
        .all(|entry| entry.proof_kind == Some(TrustProofKind::Code)
            && entry.proof_refusal == Some(TrustProofRefusal::Invalid)
            && entry.locked_secs.is_none()));
}

/// A guess at a recovery code while locked is journalled, not free.
#[tokio::test]
#[serial]
async fn a_wrong_recovery_code_during_a_lockout_is_journalled() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    for _ in 0..crate::core::trust_proof::MAX_FAILURES {
        let (_, _) = crate::api::trust::put_instance(
            State(state.clone()),
            Confirm::default(),
            set(TrustLevel::Trusted, true, Some("000000")),
        )
        .await;
    }
    let (status, _) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Trusted, true, Some("abcd-efgh-jkmn")),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let entries = state
        .db
        .with_read_conn(|conn| crate::db::trust::audit_entries(conn, 50))
        .await
        .unwrap();
    assert!(
        entries.iter().any(|entry| entry.event == "proof_refused"
            && entry.detail.contains("wrong recovery code while locked")
            && entry.proof_refusal == Some(TrustProofRefusal::RecoveryWhileLocked)),
        "{entries:?}"
    );
}

#[tokio::test]
#[serial]
async fn a_room_and_a_workflow_carry_their_own_level_and_revoke_in_one_call() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let now = chrono::Utc::now().to_rfc3339();
    let stamp = now.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO discussions(id, title, created_at, updated_at) VALUES ('r', 'r', ?1, ?1)",
                [&stamp],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (_, Json(on)) = crate::api::trust::put_room(
        State(state.clone()),
        Confirm::default(),
        Path("r".into()),
        set(TrustLevel::Trusted, true, Some(&enrolled.next_code())),
    )
    .await;
    let view = on.data.unwrap();
    assert_eq!(view.effective.level, TrustLevel::Trusted);
    assert_eq!(view.effective.source, TrustScope::Room);
    assert_eq!(view.setting.set_by.as_deref(), Some("human"));

    // Dropping the room's Trusted lifts the cap it puts on what it opens: a
    // raise, with the code (a recovery code: the step's code is spent).
    let (_, Json(off)) = crate::api::trust::delete_room(
        State(state.clone()),
        Confirm::default(),
        Path("r".into()),
        axum::body::Bytes::from(acknowledged(Some(&enrolled.recovery[0]))),
    )
    .await;
    let view = off.data.unwrap();
    assert_eq!(view.effective.level, TrustLevel::Standard);
    assert!(!view.effective.explicit);

    let (status, _) =
        crate::api::trust::get_room(State(state.clone()), Path("missing".into())).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = crate::api::trust::put_workflow(
        State(state.clone()),
        Confirm::default(),
        Path("missing".into()),
        set(TrustLevel::Standard, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
#[serial]
async fn the_overview_lists_the_policy_the_gates_use_and_what_is_never_covered() {
    let (state, _dir) = unenrolled();
    let (_, Json(overview)) = crate::api::trust::overview(State(state)).await;
    let overview = overview.data.unwrap();
    assert_eq!(overview.effects, crate::core::trust::effects());
    assert_eq!(overview.never_covered, NeverCovered::ALL.to_vec());
    assert_eq!(overview.instance.level, None);
    assert!(!overview.proof.enrolled);
    assert!(overview.sandbox.available);
}

#[tokio::test]
async fn a_destructive_action_on_kronn_data_keeps_its_confirmation_under_full_access() {
    // The destructive gate is a pure function of the request: no trust level is
    // an input, so Full access cannot lift it.
    use axum::http::Method;
    for path in [
        "/api/projects/p1",
        "/api/workflows/w1",
        "/api/discussions/d1",
    ] {
        assert!(
            crate::is_destructive(&Method::DELETE, path),
            "DELETE {path} must stay a confirmed, destructive request"
        );
    }
}

// ── Owner review (P1): grant, save and revoke are one unit ────────────────

async fn active_grants(state: &AppState) -> usize {
    state
        .db
        .with_conn(|conn| crate::db::trust::audit_entries(conn, 1000))
        .await
        .unwrap()
        .into_iter()
        .filter(|entry| entry.event == "grant" && entry.active)
        .count()
}

async fn quick_exec_count(state: &AppState) -> usize {
    state
        .db
        .with_conn(crate::db::quick_execs::list_quick_execs)
        .await
        .unwrap()
        .len()
}

/// The grant a level gave room `r` of project `p` (KT-2212 round 7: the write
/// reads the origin's project again, so the room must exist — `home`).
fn pending_quick_exec() -> crate::api::quick_execs::PendingGrant {
    crate::api::quick_execs::PendingGrant {
        origin: room("r"),
        subject: "Quick Exec \u{ab} Collect AWS \u{bb}".into(),
        project_id: Some("p".into()),
    }
}

fn approved_item(id: &str) -> QuickExec {
    QuickExec {
        id: id.into(),
        name: "Collect AWS".into(),
        icon: "x".into(),
        description: String::new(),
        project_id: Some("p".into()),
        command: "aws".into(),
        args: vec!["s3".into(), "ls".into(), "{{bucket}}".into()],
        timeout_secs: 30,
        output_format: CollectQuickExecOutputFormat::Json,
        variables: vec![],
        pinned: false,
        unmodelled_args_approved: Some(true),
        agent_written: Some(true),
        approved_by_trust: Some(true),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    }
}

/// The level read when the line was validated is lowered before it is saved:
/// the save is refused, nothing approved is persisted, no grant is journalled.
#[tokio::test]
async fn a_level_lowered_between_the_check_and_the_save_stores_no_approval() {
    let state = state();
    home(&state, &["r"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    // The gate has read Trusted and approved the line…
    let item = approved_item("qe-late");
    let pending = Some(pending_quick_exec());
    // …and the owner lowers the level before the line reaches the database.
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;

    let saved = crate::api::quick_execs::store_quick_exec(&state, &item, true, pending).await;

    assert_eq!(
        saved,
        Err(crate::api::quick_execs::TRUST_CHANGED.to_string())
    );
    assert_eq!(quick_exec_count(&state).await, 0, "nothing was persisted");
    assert_eq!(active_grants(&state).await, 0);
    assert!(grants_logged(&state, TrustApproval::QuickExecLine)
        .await
        .is_empty());
}

/// The other order: the save comes first, then the owner lowers the level; the
/// grant the save journalled is active, so the lowering finds and withdraws it.
#[tokio::test]
async fn a_level_lowered_right_after_the_save_withdraws_the_approval_it_gave() {
    let state = state();
    home(&state, &["r"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let item = approved_item("qe-first");

    crate::api::quick_execs::store_quick_exec(&state, &item, true, Some(pending_quick_exec()))
        .await
        .unwrap();
    assert_eq!(active_grants(&state).await, 1);
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;

    let stored = stored_quick_exec(&state, "qe-first").await;
    assert_eq!(stored.unmodelled_args_approved, None);
    assert_eq!(stored.approved_by_trust, None);
    assert_eq!(active_grants(&state).await, 0);
    assert_eq!(withdrawn_logged(&state).await.len(), 1);
}

/// Saves and the lowering racing for real: whatever the interleaving, no
/// approved line is left without an active grant, and none stays approved.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn racing_saves_and_a_lowering_never_leave_an_approval_behind() {
    for round in 0..8 {
        let state = state();
        home(&state, &["r"]).await;
        set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
        let mut saves = Vec::new();
        for n in 0..12 {
            let state = state.clone();
            saves.push(tokio::spawn(async move {
                let mut line = at_home(quick_exec("aws", &["s3", "ls", "{{bucket}}"]));
                line.name = format!("Collect {round}-{n}");
                crate::api::quick_execs::create_as_in(state, line, true, room("r")).await
            }));
        }
        let lowering = {
            let state = state.clone();
            tokio::spawn(async move {
                set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await
            })
        };
        for save in saves {
            let Json(response) = save.await.unwrap();
            // A save either lands or is refused because the level went down.
            assert!(
                response.success
                    || response.error.as_deref() == Some(crate::api::quick_execs::TRUST_CHANGED),
                "{:?}",
                response.error
            );
        }
        lowering.await.unwrap();

        let rows = state
            .db
            .with_conn(crate::db::quick_execs::list_quick_execs)
            .await
            .unwrap();
        assert!(
            rows.iter().all(|row| row.approved_by_trust != Some(true)
                && row.unmodelled_args_approved != Some(true)),
            "round {round}: a line stayed approved after the level went down"
        );
        assert_eq!(active_grants(&state).await, 0, "round {round}");
    }
}

/// The Exec steps are approved on the workflow as stored now: an edit made
/// since the response was built is kept, not overwritten by the older copy.
#[tokio::test]
async fn a_level_approval_of_exec_steps_does_not_overwrite_a_concurrent_edit() {
    let state = state();
    let Json(created) = create_as(
        state.clone(),
        exec_workflow_at_home(&state, serde_json::json!(["s3", "ls", "{{x}}"])).await,
        WorkflowWriter::Agent,
    )
    .await;
    let id = created.data.as_ref().unwrap().id.clone();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    // A human renames the workflow after the agent's response was built.
    let rename = id.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE workflows SET name = 'renamed by a human' WHERE id = ?1",
                [&rename],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let granted = approve_exec_steps_by_trust(&state, created, &room("r")).await;

    let workflow = granted.data.unwrap();
    assert_eq!(workflow.name, "renamed by a human");
    let stored = state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.name, "renamed by a human");
    assert_eq!(stored.steps[0].exec_unmodelled_args_approved, Some(true));
}

/// Owner review (P1) 2: the room badge writes an explicit Standard; what the
/// room got from the instance is withdrawn with it, and another room keeps its own.
#[tokio::test]
async fn revoking_a_room_withdraws_what_it_inherited_from_the_instance() {
    let state = state();
    home(&state, &["mine", "other"]).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let mine = crate::api::quick_execs::create_as_in(
        state.clone(),
        at_home(quick_exec("aws", &["s3", "ls", "{{bucket}}"])),
        true,
        room("mine"),
    )
    .await
    .0
    .data
    .unwrap();
    let other = crate::api::quick_execs::create_as_in(
        state.clone(),
        at_home(quick_exec("aws", &["ec2", "describe", "{{id}}"])),
        true,
        room("other"),
    )
    .await
    .0
    .data
    .unwrap();
    assert_eq!(mine.approved_by_trust, Some(true));

    // The one-click revoke of the room "mine".
    set_level(&state, TrustScope::Room, Some("mine"), TrustLevel::Standard).await;

    let mine = stored_quick_exec(&state, &mine.id).await;
    assert_eq!(mine.unmodelled_args_approved, None);
    assert_eq!(mine.approved_by_trust, None);
    let other = stored_quick_exec(&state, &other.id).await;
    assert_eq!(
        other.approved_by_trust,
        Some(true),
        "another room is untouched"
    );
    assert_eq!(withdrawn_logged(&state).await.len(), 1);
}

/// A Quick Exec the level approved, in room "r", read as an editor would.
async fn trusted_quick_exec(state: &AppState) -> QuickExec {
    home(state, &["r"]).await;
    set_level(state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let created = crate::api::quick_execs::create_as_in(
        state.clone(),
        at_home(quick_exec("aws", &["s3", "ls", "{{bucket}}"])),
        true,
        room("r"),
    )
    .await
    .0
    .data
    .unwrap();
    stored_quick_exec(state, &created.id).await
}

/// Owner follow-up (P1): a metadata-only edit loads the approved line, the
/// level is lowered (the approval is withdrawn), then the edit finishes with
/// the line it loaded. The stale approval must not come back, with no grant
/// left for a later revoke to withdraw.
#[tokio::test]
async fn an_unchanged_line_save_interrupted_by_a_revoke_does_not_restore_the_approval() {
    let state = state();
    let mut loaded = trusted_quick_exec(&state).await;
    assert_eq!(loaded.approved_by_trust, Some(true));

    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;
    loaded.description = "metadata only".into();
    crate::api::quick_execs::store_quick_exec(&state, &loaded, false, None)
        .await
        .unwrap();

    let stored = stored_quick_exec(&state, &loaded.id).await;
    assert_eq!(stored.description, "metadata only", "the edit itself lands");
    assert_eq!(stored.unmodelled_args_approved, None);
    assert_eq!(stored.approved_by_trust, None);
    assert!(!runs(&stored), "the line waits for a human again");
    assert_eq!(active_grants(&state).await, 0);
    // A second revoke finds nothing to withdraw and nothing left approved.
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Standard).await;
    let stored = stored_quick_exec(&state, &loaded.id).await;
    assert_eq!(stored.unmodelled_args_approved, None);
    assert_eq!(stored.approved_by_trust, None);
}

/// Control: with no revoke in between, the edit keeps the level's approval and
/// its grant stays active (so a later revoke still withdraws it).
#[tokio::test]
async fn an_unchanged_line_save_keeps_a_live_level_approval_and_its_grant() {
    let state = state();
    let mut loaded = trusted_quick_exec(&state).await;
    loaded.description = "metadata only".into();

    crate::api::quick_execs::store_quick_exec(&state, &loaded, false, None)
        .await
        .unwrap();

    let stored = stored_quick_exec(&state, &loaded.id).await;
    assert_eq!(stored.unmodelled_args_approved, Some(true));
    assert_eq!(stored.approved_by_trust, Some(true));
    assert_eq!(active_grants(&state).await, 1);
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;
    assert_eq!(
        stored_quick_exec(&state, &loaded.id)
            .await
            .approved_by_trust,
        None
    );
}

/// The stale mark is dropped, but a human's own approval of that very line,
/// given after the revoke, is not.
#[tokio::test]
async fn a_stale_level_mark_does_not_erase_a_humans_approval_given_since() {
    let state = state();
    let mut loaded = trusted_quick_exec(&state).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;
    let mut by_human = stored_quick_exec(&state, &loaded.id).await;
    by_human.unmodelled_args_approved = Some(true);
    state
        .db
        .with_conn(move |conn| crate::db::quick_execs::update_quick_exec(conn, &by_human))
        .await
        .unwrap();

    loaded.description = "metadata only".into();
    crate::api::quick_execs::store_quick_exec(&state, &loaded, false, None)
        .await
        .unwrap();

    let stored = stored_quick_exec(&state, &loaded.id).await;
    assert_eq!(stored.unmodelled_args_approved, Some(true));
    assert_eq!(stored.approved_by_trust, None);
}

/// The same, for the Exec steps of a workflow: a save that read the workflow
/// before a revoke must not write the withdrawn approval back.
#[tokio::test]
async fn a_workflow_save_interrupted_by_a_revoke_does_not_restore_the_approval() {
    use crate::api::workflows::{before_write_hook, update_as};
    let state = state();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let Json(created) = create_as(
        state.clone(),
        exec_workflow_at_home(&state, serde_json::json!(["s3", "ls", "{{x}}"])).await,
        WorkflowWriter::Agent,
    )
    .await;
    let workflow = approve_exec_steps_by_trust(&state, created, &room("r"))
        .await
        .data
        .unwrap();
    assert_eq!(workflow.steps[0].exec_approved_by_trust, Some(true));

    let (reached, resume) = before_write_hook::arm(&workflow.id);
    let edit = {
        let (state, id) = (state.clone(), workflow.id.clone());
        tokio::spawn(async move {
            let rename = serde_json::from_value(serde_json::json!({ "name": "renamed" })).unwrap();
            update_as(state, id, rename, WorkflowWriter::Human).await
        })
    };
    // The edit has read the approved workflow; the owner revokes; the edit goes on.
    reached.notified().await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;
    resume.notify_one();
    let Json(response) = edit.await.unwrap();
    assert!(response.success, "{:?}", response.error);

    let answered = response.data.unwrap();
    assert_eq!(answered.steps[0].exec_approved_by_trust, None);
    let id = workflow.id.clone();
    let stored = state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.name, "renamed", "the edit itself lands");
    assert_eq!(stored.steps[0].exec_unmodelled_args_approved, None);
    assert_eq!(stored.steps[0].exec_approved_by_trust, None);
    assert!(crate::core::inline_code::runtime_refusal(&stored.steps[0]).is_some());
    assert_eq!(active_grants(&state).await, 0);
}

/// KT-1490 — a request the MCP bridge marked as an agent's (no bridge token) is
/// the agent channel on the trust routes, even with an `Origin` a script can set.
#[tokio::test]
async fn an_agent_marked_request_is_the_agent_channel_on_the_trust_routes() {
    use axum::extract::FromRequestParts;

    async fn channel_of(marked: bool, origin: bool) -> Channel {
        let mut request = axum::http::Request::builder().uri("/api/trust/instance");
        if origin {
            request = request.header("origin", "http://localhost:5173");
        }
        let (mut parts, _) = request.body(()).unwrap().into_parts();
        if marked {
            parts
                .extensions
                .insert(crate::core::bridge_token::AgentMarker::default());
        }
        let Ok(confirm) = Confirm::from_request_parts(&mut parts, &()).await;
        confirm.channel_for_tests()
    }

    assert_eq!(channel_of(true, false).await, Channel::Bridge);
    assert_eq!(channel_of(true, true).await, Channel::Bridge);
    assert_eq!(channel_of(false, true).await, Channel::Ui);
    assert_eq!(channel_of(false, false).await, Channel::Http);
}

/// A room with a running turn (its dispatch is claimed and its cancellation token
/// registered), and a `code` grant on another project that `level` gave it.
/// Returns the token of the running turn.
async fn room_running_a_turn_with_a_code_grant_given_by(
    state: &AppState,
    scope: TrustScope,
    scope_id: Option<&str>,
    level: TrustLevel,
) -> tokio_util::sync::CancellationToken {
    state
        .db
        .with_conn(|conn| {
            let now = chrono::Utc::now().to_rfc3339();
            for id in ["app", "infra"] {
                conn.execute(
                    "INSERT INTO projects(id, name, path, created_at, updated_at) VALUES (?1, ?1, '/tmp/' || ?1, ?2, ?2)",
                    rusqlite::params![id, now],
                )?;
            }
            conn.execute(
                "INSERT INTO discussions(id, title, project_id, created_at, updated_at) VALUES ('room', 'room', 'app', ?1, ?1)",
                [&now],
            )?;
            conn.execute(
                "INSERT INTO messages (id, discussion_id, role, channel, content, timestamp, sort_order, received_at) \
                 VALUES ('u1', 'room', 'User', 'main', 'go', ?1, 0, ?1)",
                [&now],
            )?;
            crate::db::agent_dispatch::enqueue(
                conn,
                crate::db::agent_dispatch::NewAgentDispatchJob {
                    id: "job-1",
                    discussion_id: "room",
                    trigger_message_id: "u1",
                    trigger_sort_order: 0,
                    dedupe_key: "turn:1",
                    agent_override: None,
                    chain_prompt_ids: &[],
                    batch_item: None,
                    group_id: None,
                    group_concurrency_limit: None,
                },
            )?;
            assert!(crate::db::agent_dispatch::claim(conn, "job-1")?.is_some());
            Ok(())
        })
        .await
        .unwrap();
    let token = tokio_util::sync::CancellationToken::new();
    state
        .cancel_registry
        .lock()
        .unwrap()
        .insert("job-1".into(), token.clone());

    set_level(state, scope, scope_id, level).await;
    state
        .db
        .with_conn(move |conn| {
            let (_, by) = crate::db::discussion_scope::file_request_with_trust(
                conn,
                "room",
                Some("infra"),
                "infra",
                crate::models::discussion_scope::ScopeAccess::Code,
                "needed",
                "@claude",
                &[],
            )?;
            assert_eq!(by, Some(level), "{level:?} grants the code request");
            Ok(())
        })
        .await
        .unwrap();
    assert!(!token.is_cancelled());
    token
}

/// KT-1491 — lowering the level through the API takes back the `code` grant it
/// gave, and the turn that is running in that room (it still has the checkout
/// open for writing) is stopped, so the next one launches without it. Driven
/// through the real route: a handler that forgot the stop fails here.
#[tokio::test]
async fn lowering_the_level_through_the_api_stops_the_turn_holding_a_code_grant_it_gave() {
    let state = state();
    let token = room_running_a_turn_with_a_code_grant_given_by(
        &state,
        TrustScope::Instance,
        None,
        TrustLevel::Full,
    )
    .await;

    let (status, Json(lowered)) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::default(),
        set(TrustLevel::Standard, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", lowered.error);
    assert!(token.is_cancelled(), "the running turn must be stopped");
}

/// The same for dropping the override that gave the grant (the DELETE route).
#[tokio::test]
async fn dropping_the_override_through_the_api_stops_the_turn_holding_a_code_grant_it_gave() {
    let state = state();
    let token = room_running_a_turn_with_a_code_grant_given_by(
        &state,
        TrustScope::Room,
        Some("room"),
        TrustLevel::Full,
    )
    .await;

    let (status, Json(dropped)) = crate::api::trust::delete_room(
        State(state.clone()),
        Confirm::default(),
        axum::extract::Path("room".to_owned()),
        Default::default(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", dropped.error);
    assert!(token.is_cancelled(), "the running turn must be stopped");
}

/// The switch as the screen sends it: turning it on carries the dialog's confirmation.
async fn switch(
    state: &AppState,
    confirm: Confirm,
    agent: AgentType,
    on: bool,
) -> (StatusCode, ApiResponse<()>) {
    switch_acknowledged(state, confirm, agent, on, on).await
}

async fn switch_acknowledged(
    state: &AppState,
    confirm: Confirm,
    agent: AgentType,
    on: bool,
    acknowledged_risks: bool,
) -> (StatusCode, ApiResponse<()>) {
    let (status, Json(reply)) = crate::api::setup::set_agent_access(
        State(state.clone()),
        confirm,
        Json(crate::models::SetAgentAccessRequest {
            agent,
            full_access: on,
            acknowledged_risks,
        }),
    )
    .await;
    (status, reply)
}

// KT-2103 N2, decision 7 — the old switch is a trust write: raising it asks the
// confirmation always, and the authenticator code when one is enrolled. An
// agent's bridge call cannot lift it without a code. Lowering asks nothing,
// except on the bridge channel.
#[tokio::test]
#[serial]
async fn the_old_switch_raised_asks_the_strong_confirmation_of_the_trust_routes() {
    let codex = AgentType::Codex;
    let level = |state: &AppState| {
        let state = state.clone();
        async move {
            state
                .db
                .with_read_conn(|conn| {
                    crate::core::access_launch::level_for(
                        conn,
                        &TrustOrigin::default(),
                        &AgentType::Codex,
                        false,
                    )
                })
                .await
                .unwrap()
                .0
        }
    };
    let (state, _dir) = unenrolled();
    // Without the confirmation: refused, nothing written.
    let (status, reply) = switch_acknowledged(
        &state,
        Confirm::on(Channel::Http),
        codex.clone(),
        true,
        false,
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert!(!state.config.read().await.agents.full_access_for(&codex));
    assert_eq!(level(&state).await, TrustLevel::Standard);
    // An agent's bridge call has no code to give with no enrolment (N2).
    let (status, reply) = switch(&state, bridge(), codex.clone(), true).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{:?}", reply.error);
    assert_eq!(reply.error_code.as_deref(), Some("not_enrolled"));
    assert_eq!(level(&state).await, TrustLevel::Standard);
    // Decision 7: with no authenticator enrolled, the confirmation alone turns
    // it on — the setup wizard of a fresh install.
    let (status, reply) = switch(&state, Confirm::on(Channel::Ui), codex.clone(), true).await;
    assert!(
        status == StatusCode::OK && reply.success,
        "{:?}",
        reply.error
    );
    assert!(state.config.read().await.agents.full_access_for(&codex));
    assert_eq!(level(&state).await, TrustLevel::Full);
    let (status, reply) = switch(&state, Confirm::on(Channel::Ui), codex.clone(), false).await;
    assert!(
        status == StatusCode::OK && reply.success,
        "{:?}",
        reply.error
    );

    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let (status, reply) = switch(&state, Confirm::on(Channel::Ui), codex.clone(), true).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // The screen asks for the code, as for every protected route.
    assert_eq!(
        reply.error_code.as_deref(),
        Some("strong_confirmation_required")
    );
    let confirm = Confirm::on(Channel::Ui).with_header(&enrolled.next_code());
    let (_, reply) = switch(&state, confirm, codex.clone(), true).await;
    assert!(reply.success, "{:?}", reply.error);
    assert!(state.config.read().await.agents.full_access_for(&codex));
    assert_eq!(level(&state).await, TrustLevel::Full);
    let (status, _) = switch(&state, Confirm::on(Channel::Bridge), codex.clone(), false).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(state.config.read().await.agents.full_access_for(&codex));
    // One gate: the handler's, as for the trust routes, and the bridge reaches it with a code.
    assert_eq!(
        crate::core::strong_confirm::protection("POST", "/api/config/agent-access"),
        crate::core::strong_confirm::Protection::Open
    );
    assert!(crate::core::bridge_token::trust_confirm_route(
        "POST",
        "/api/config/agent-access"
    ));
}

// KT-2103 RED-5.1 — turning a native agent off stops its running turns and runs
// too, and writes no level row: its switch is its enable.
#[tokio::test]
#[serial]
async fn turning_a_native_agent_off_stops_its_turns_and_runs() {
    let (state, _dir) = unenrolled();
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "INSERT INTO discussions (id, title, agent, language, created_at, updated_at)
                     VALUES ('d-open', 'Room', 'OpenCode', 'en', datetime('now'), datetime('now'));
                 INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order)
                     VALUES ('m-open', 'd-open', 'User', 'go', '2026-01-01T00:00:00Z', 1);
                 INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id,
                     trigger_sort_order, dedupe_key, chain_prompt_ids_json, status,
                     available_at, created_at, updated_at)
                     VALUES ('job-open', 'd-open', 'm-open', 1, 'job-open', '[]', 'Running',
                     '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                     VALUES ('wf-open', 'w', '{}', '[{\"name\":\"s\",\"agent\":\"OpenCode\"}]',
                     datetime('now'), datetime('now'));
                 INSERT INTO workflow_runs (id, workflow_id, status, started_at)
                     VALUES ('run-open', 'wf-open', 'Running', datetime('now'));",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let token = tokio_util::sync::CancellationToken::new();
    state
        .cancel_registry
        .lock()
        .unwrap()
        .insert("job-open".into(), token.clone());
    let (_, reply) = switch(&state, Confirm::on(Channel::Ui), AgentType::OpenCode, false).await;
    assert!(reply.success, "{:?}", reply.error);
    assert!(token.is_cancelled());
    let (run, rows): (String, i64) = state
        .db
        .with_read_conn(|conn| {
            Ok((
                conn.query_row(
                    "SELECT status FROM workflow_runs WHERE id = 'run-open'",
                    [],
                    |row| row.get(0),
                )?,
                conn.query_row("SELECT COUNT(*) FROM trust_agent_levels", [], |row| {
                    row.get(0)
                })?,
            ))
        })
        .await
        .unwrap();
    assert_eq!((run.as_str(), rows), ("Cancelled", 0));
}

// ── KT-2103 — one agent's exception, through its routes ────────────────────

async fn put_agent_route(
    state: &AppState,
    confirm: Confirm,
    scope: TrustScope,
    id: Option<&str>,
    agent: &str,
    body: Json<SetTrustRequest>,
) -> (StatusCode, ApiResponse<crate::api::trust::TrustScopeView>) {
    let (state, agent, id) = (
        State(state.clone()),
        agent.to_owned(),
        id.map(str::to_owned),
    );
    let (status, Json(reply)) = match scope {
        TrustScope::Instance => {
            crate::api::trust::put_instance_agent(state, confirm, Path(agent), body).await
        }
        TrustScope::Room => {
            crate::api::trust::put_room_agent(state, confirm, Path((id.unwrap(), agent)), body)
                .await
        }
        TrustScope::Workflow => {
            crate::api::trust::put_workflow_agent(state, confirm, Path((id.unwrap(), agent)), body)
                .await
        }
    };
    (status, reply)
}

async fn delete_agent_route(
    state: &AppState,
    confirm: Confirm,
    scope: TrustScope,
    id: Option<&str>,
    agent: &str,
    body: &str,
) -> (StatusCode, ApiResponse<crate::api::trust::TrustScopeView>) {
    let (state, agent, id) = (
        State(state.clone()),
        agent.to_owned(),
        id.map(str::to_owned),
    );
    let body = axum::body::Bytes::from(body.to_owned());
    let (status, Json(reply)) = match scope {
        TrustScope::Instance => {
            crate::api::trust::delete_instance_agent(state, confirm, Path(agent), body).await
        }
        TrustScope::Room => {
            crate::api::trust::delete_room_agent(state, confirm, Path((id.unwrap(), agent)), body)
                .await
        }
        TrustScope::Workflow => {
            crate::api::trust::delete_workflow_agent(
                state,
                confirm,
                Path((id.unwrap(), agent)),
                body,
            )
            .await
        }
    };
    (status, reply)
}

/// The level a launch of `agent` from `origin` runs under (the old switch off).
async fn launch_level(state: &AppState, origin: TrustOrigin, agent: AgentType) -> TrustLevel {
    state
        .db
        .with_read_conn(move |conn| {
            crate::core::access_launch::level_for(conn, &origin, &agent, false)
        })
        .await
        .unwrap()
        .0
}

/// A room whose turn by `agent` is running, and the token that stops it.
async fn running_turn(
    state: &AppState,
    room: &str,
    agent: &str,
) -> tokio_util::sync::CancellationToken {
    let (id, agent) = (room.to_owned(), agent.to_owned());
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, created_at, updated_at)
                 VALUES (?1, 'Room', ?2, 'en', datetime('now'), datetime('now'))",
                rusqlite::params![id, agent],
            )?;
            conn.execute(
                "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order)
                 VALUES (?1, ?2, 'User', 'go', '2026-01-01T00:00:00Z', 1)",
                rusqlite::params![format!("m-{id}"), id],
            )?;
            conn.execute(
                "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id,
                     trigger_sort_order, dedupe_key, chain_prompt_ids_json, status,
                     available_at, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 1, ?1, '[]', 'Running', '2026-01-01T00:00:00Z',
                     '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                rusqlite::params![format!("job-{id}"), id, format!("m-{id}")],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let token = tokio_util::sync::CancellationToken::new();
    state
        .cancel_registry
        .lock()
        .unwrap()
        .insert(format!("job-{room}"), token.clone());
    token
}

async fn agent_rows(state: &AppState) -> Vec<(String, String, String, String, String)> {
    state
        .db
        .with_read_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT scope, scope_id, agent, level, origin FROM trust_agent_levels \
                 WHERE agent != '__switch_migration__' ORDER BY scope, scope_id, agent",
            )?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
        .unwrap()
}

// Decision 7 on an agent's own level: with no authenticator enrolled, the
// confirmation alone raises it; without the confirmation nothing is written.
// The exception lifts that agent only, and is a human row.
#[tokio::test]
#[serial]
async fn an_agent_raise_without_an_authenticator_needs_only_the_confirmation() {
    let (state, _dir) = unenrolled();
    let instance = TrustScope::Instance;
    let (status, _) = put_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        instance,
        None,
        "ClaudeCode",
        set(TrustLevel::Full, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(agent_rows(&state).await.is_empty(), "nothing written");
    let (status, reply) = put_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        instance,
        None,
        "ClaudeCode",
        set_unprotected(TrustLevel::Full, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let origin = TrustOrigin::default;
    assert_eq!(
        launch_level(&state, origin(), AgentType::ClaudeCode).await,
        TrustLevel::Full
    );
    assert_eq!(
        launch_level(&state, origin(), AgentType::Codex).await,
        TrustLevel::Standard,
        "another agent keeps the scope's level"
    );
    assert_eq!(
        agent_rows(&state).await,
        vec![(
            "instance".into(),
            String::new(),
            "ClaudeCode".into(),
            "full".into(),
            "human".into()
        )]
    );
    assert!(audit(&state).await.iter().any(|line| line.event == "proof"
        && line.detail.contains("no authenticator enrolled")
        && line.subject == "PUT /api/trust/instance/agents/{agent} · instance/ClaudeCode"));
}

// With an authenticator enrolled, an agent's raise needs its code: missing or
// wrong is refused and nothing is written; the right code raises it.
#[tokio::test]
#[serial]
async fn an_agent_raise_with_an_authenticator_needs_its_code() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                     VALUES ('wf', 'w', '{}', '[]', datetime('now'), datetime('now'));",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    for proof in [None, Some("000000")] {
        let (status, _) = put_agent_route(
            &state,
            Confirm::on(Channel::Ui),
            TrustScope::Workflow,
            Some("wf"),
            "Codex",
            set_unprotected(TrustLevel::Trusted, proof),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{proof:?}");
    }
    assert!(agent_rows(&state).await.is_empty());
    let (status, reply) = put_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        TrustScope::Workflow,
        Some("wf"),
        "Codex",
        set_unprotected(TrustLevel::Trusted, Some(&enrolled.next_code())),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(
        launch_level(&state, TrustOrigin::workflow("wf"), AgentType::Codex).await,
        TrustLevel::Trusted
    );
    assert_eq!(
        launch_level(&state, TrustOrigin::default(), AgentType::Codex).await,
        TrustLevel::Standard,
        "the workflow's exception does not reach the instance"
    );
}

// Lowering one agent in a room asks nothing and stops that agent's running
// turn; another agent's turn keeps running. A bridge call needs a code even
// to lower.
#[tokio::test]
#[serial]
async fn lowering_an_agent_stops_its_running_turns_and_spares_the_others() {
    let (state, _dir) = unenrolled();
    let claude = running_turn(&state, "room-c", "ClaudeCode").await;
    let codex = running_turn(&state, "room-x", "Codex").await;
    for room in ["room-c", "room-x"] {
        set_level(&state, TrustScope::Room, Some(room), TrustLevel::Full).await;
    }
    let (status, _) = put_agent_route(
        &state,
        bridge(),
        TrustScope::Room,
        Some("room-c"),
        "ClaudeCode",
        set(TrustLevel::Standard, false, None),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::FORBIDDEN,
        "the bridge always needs a code"
    );
    assert!(!claude.is_cancelled());
    let (status, reply) = put_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        TrustScope::Room,
        Some("room-c"),
        "ClaudeCode",
        set(TrustLevel::Standard, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(
        launch_level(&state, TrustOrigin::room("room-c"), AgentType::ClaudeCode).await,
        TrustLevel::Standard
    );
    assert!(claude.is_cancelled(), "the lowered agent's turn is stopped");
    assert!(!codex.is_cancelled(), "another agent's turn keeps running");
}

// KT-2103 E — the owner removes a migration row of the old switch explicitly.
// The row left the agent unconfined: removing it is a lowering, asks nothing
// and stops that agent's running turn.
#[tokio::test]
#[serial]
async fn removing_a_migration_row_is_a_lowering_that_stops_the_agent() {
    let (state, _dir) = unenrolled();
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::migrate_agent_switches(conn, &[("ClaudeCode".into(), true)])
        })
        .await
        .unwrap();
    let turn = running_turn(&state, "room-m", "ClaudeCode").await;
    assert_eq!(
        launch_level(&state, TrustOrigin::room("room-m"), AgentType::ClaudeCode).await,
        TrustLevel::Full
    );
    let (status, reply) = delete_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        TrustScope::Instance,
        None,
        "ClaudeCode",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert!(
        agent_rows(&state).await.is_empty(),
        "the migration row is gone"
    );
    assert_eq!(
        launch_level(&state, TrustOrigin::room("room-m"), AgentType::ClaudeCode).await,
        TrustLevel::Standard
    );
    assert!(turn.is_cancelled(), "the agent's running turn is stopped");
    // The marker of the boot migration stays: the migration never runs again.
    let marker: i64 = state
        .db
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM trust_agent_levels WHERE agent = '__switch_migration__'",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(marker, 1);
}

// Dropping an exception that would raise the agent (a lower exception under a
// higher scope) is a raise: it asks the confirmation and, with an
// authenticator, the code.
#[tokio::test]
#[serial]
async fn dropping_an_exception_that_would_raise_the_agent_asks_the_raise_gates() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    let (status, reply) = put_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        TrustScope::Instance,
        None,
        "Codex",
        set(TrustLevel::Standard, false, None),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "lowering asks nothing: {:?}",
        reply.error
    );
    let delete = |body: &'static str| {
        let state = state.clone();
        async move {
            delete_agent_route(
                &state,
                Confirm::on(Channel::Ui),
                TrustScope::Instance,
                None,
                "Codex",
                body,
            )
            .await
            .0
        }
    };
    assert_eq!(delete("").await, StatusCode::BAD_REQUEST, "no confirmation");
    let confirmed = r#"{"acknowledged_risks":true,"acknowledged_vault_unprotected":true}"#;
    assert_eq!(delete(confirmed).await, StatusCode::FORBIDDEN, "no code");
    assert_eq!(
        launch_level(&state, TrustOrigin::default(), AgentType::Codex).await,
        TrustLevel::Standard,
        "nothing dropped"
    );
    let with_code = serde_json::json!({
        "acknowledged_risks": true,
        "acknowledged_vault_unprotected": true,
        "proof": enrolled.next_code(),
    })
    .to_string();
    let (status, reply) = delete_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        TrustScope::Instance,
        None,
        "Codex",
        &with_code,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(
        launch_level(&state, TrustOrigin::default(), AgentType::Codex).await,
        TrustLevel::Full
    );
}

// The routes address a CLI agent's own level and nothing else: not the marker
// of the boot migration, not an HTTP agent, not a room that does not exist.
#[tokio::test]
#[serial]
async fn the_agent_routes_reach_nothing_but_an_agents_level() {
    let (state, _dir) = unenrolled();
    state
        .db
        .with_conn(|conn| crate::db::trust::migrate_agent_switches(conn, &[]))
        .await
        .unwrap();
    for agent in ["__switch_migration__", "Ollama", "Custom", "claude_code"] {
        for level in [TrustLevel::Full, TrustLevel::Standard] {
            let (status, _) = put_agent_route(
                &state,
                Confirm::on(Channel::Ui),
                TrustScope::Instance,
                None,
                agent,
                set_unprotected(level, None),
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{agent}");
        }
        let (status, _) = delete_agent_route(
            &state,
            Confirm::on(Channel::Ui),
            TrustScope::Instance,
            None,
            agent,
            "",
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{agent}");
    }
    let (status, _) = put_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        TrustScope::Room,
        Some("no-such-room"),
        "ClaudeCode",
        set_unprotected(TrustLevel::Full, None),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let marker: (i64, String) = state
        .db
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*), MAX(level) FROM trust_agent_levels",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(
        marker,
        (1, "standard".to_owned()),
        "only the marker, as it was"
    );
}

// KT-2103 — the scope view lists each CLI agent's level as its launches get it,
// where it comes from, and the migration rows the one-time card offers to
// remove. A migration row reads as "unconfined (previous setting)": it never
// raises the level project reach and approvals follow.
#[tokio::test]
#[serial]
async fn the_scope_view_lists_each_agents_level_and_where_it_comes_from() {
    use crate::api::trust::{AgentAccessSource, AgentMigrationRow};
    let (state, _dir) = unenrolled();
    let instance = |state: &AppState| {
        let state = state.clone();
        async move {
            let (_, Json(reply)) = crate::api::trust::get_instance(State(state)).await;
            reply.data.unwrap()
        }
    };
    let row = |view: &crate::api::trust::TrustScopeView, agent: AgentType| {
        view.agents
            .iter()
            .find(|row| row.agent == agent)
            .cloned()
            .unwrap()
    };
    let view = instance(&state).await;
    assert_eq!(view.agents.len(), crate::api::trust::ACCESS_AGENTS.len());
    assert!(view
        .agents
        .iter()
        .all(|row| row.level == TrustLevel::Standard
            && row.source == AgentAccessSource::Default
            && !row.agent_exception
            && !row.migrated));
    assert!(!view.instance_level_explicit);
    assert!(view.migration_rows.is_empty());

    state
        .db
        .with_conn(|conn| {
            crate::db::trust::migrate_agent_switches(conn, &[("ClaudeCode".into(), true)])
        })
        .await
        .unwrap();
    let view = instance(&state).await;
    let claude = row(&view, AgentType::ClaudeCode);
    assert_eq!(
        (
            claude.level,
            claude.source,
            claude.agent_exception,
            claude.migrated
        ),
        (TrustLevel::Full, AgentAccessSource::Instance, true, true)
    );
    assert_eq!(
        claude.reach_level,
        TrustLevel::Standard,
        "a migration row widens no reach"
    );
    assert_eq!(
        row(&view, AgentType::Codex).source,
        AgentAccessSource::Default
    );
    assert_eq!(
        view.migration_rows,
        vec![AgentMigrationRow {
            scope: TrustScope::Instance,
            scope_id: None,
            agent: AgentType::ClaudeCode,
            level: TrustLevel::Full,
            effective: TrustLevel::Full,
            grants: true,
        }]
    );

    // Choosing the instance level never removes the migration rows.
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let view = instance(&state).await;
    assert!(view.instance_level_explicit);
    assert_eq!(view.migration_rows.len(), 1);
    assert_eq!(
        row(&view, AgentType::Codex).source,
        AgentAccessSource::Instance
    );

    // A room: its level, and an exception written there for one agent.
    running_turn(&state, "room-v", "Codex").await;
    set_level(&state, TrustScope::Room, Some("room-v"), TrustLevel::Full).await;
    let (status, reply) = put_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        TrustScope::Room,
        Some("room-v"),
        "Codex",
        set(TrustLevel::Standard, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let view = reply.data.unwrap();
    let codex = row(&view, AgentType::Codex);
    assert_eq!(
        (
            codex.level,
            codex.source,
            codex.source_id.as_deref(),
            codex.agent_exception,
            codex.migrated
        ),
        (
            TrustLevel::Standard,
            AgentAccessSource::Room,
            Some("room-v"),
            true,
            false
        )
    );
    assert_eq!(
        codex.reach_level,
        TrustLevel::Full,
        "reach follows the room"
    );
    let gemini = row(&view, AgentType::GeminiCli);
    assert_eq!(
        (gemini.level, gemini.source, gemini.agent_exception),
        (TrustLevel::Full, AgentAccessSource::Room, false)
    );
}

// ── a write is a raise when any agent's level rises (review of lane BE) ────

async fn a_room(state: &AppState, id: &str) {
    let id = id.to_owned();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, created_at, updated_at)
                 VALUES (?1, 'Room', 'ClaudeCode', 'en', datetime('now'), datetime('now'))",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

/// One agent's row written by the owner, outside the routes.
async fn owner_agent_row(
    state: &AppState,
    scope: TrustScope,
    id: Option<&str>,
    agent: &str,
    level: TrustLevel,
) {
    let (id, agent) = (id.map(str::to_owned), agent.to_owned());
    state
        .db
        .with_conn(move |conn| {
            crate::db::trust::set_agent_level(
                conn,
                scope,
                id.as_deref(),
                &agent,
                level,
                crate::db::trust::AgentLevelOrigin::Human,
                "Romu",
            )
        })
        .await
        .unwrap();
}

/// The level a launch gets with the old switch as `switch_on` says.
async fn switched_level(
    state: &AppState,
    origin: TrustOrigin,
    agent: AgentType,
    switch_on: bool,
) -> TrustLevel {
    state
        .db
        .with_read_conn(move |conn| {
            crate::core::access_launch::level_for(conn, &origin, &agent, switch_on)
        })
        .await
        .unwrap()
        .0
}

async fn room_setting(state: &AppState, id: &str) -> Option<TrustLevel> {
    let id = id.to_owned();
    state
        .db
        .with_read_conn(move |conn| {
            crate::db::trust::get_setting(conn, TrustScope::Room, Some(&id))
        })
        .await
        .unwrap()
        .level
}

async fn put_room(
    state: &AppState,
    confirm: Confirm,
    id: &str,
    body: Json<SetTrustRequest>,
) -> (StatusCode, ApiResponse<crate::api::trust::TrustScopeView>) {
    let (status, Json(reply)) =
        crate::api::trust::put_room(State(state.clone()), confirm, Path(id.to_owned()), body).await;
    (status, reply)
}

async fn delete_room(
    state: &AppState,
    confirm: Confirm,
    id: &str,
    body: &str,
) -> (StatusCode, ApiResponse<crate::api::trust::TrustScopeView>) {
    let (status, Json(reply)) = crate::api::trust::delete_room(
        State(state.clone()),
        confirm,
        Path(id.to_owned()),
        axum::body::Bytes::from(body.to_owned()),
    )
    .await;
    (status, reply)
}

fn acknowledged(proof: Option<&str>) -> String {
    serde_json::json!({
        "acknowledged_risks": true,
        "acknowledged_vault_unprotected": true,
        "proof": proof,
    })
    .to_string()
}

/// An unmarked loopback call (an agent's `curl`): the plain HTTP channel.
fn http() -> Confirm {
    Confirm::on(Channel::Http)
}

// RED-1 — a room set at the level already in force would lift the agent an
// exception held lower: a raise, which asks the code. Below it, without the
// code, the room's level only confines and lifts no one; with it, it grants.
#[tokio::test]
#[serial]
async fn a_scope_put_that_lifts_one_agent_needs_the_code() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    owner_agent_row(
        &state,
        TrustScope::Instance,
        None,
        "Codex",
        TrustLevel::Standard,
    )
    .await;
    a_room(&state, "r").await;
    let codex_in_r = || launch_level(&state, TrustOrigin::room("r"), AgentType::Codex);
    assert_eq!(codex_in_r().await, TrustLevel::Standard);
    let (status, reply) =
        put_room(&state, http(), "r", set_unprotected(TrustLevel::Full, None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{:?}", reply.error);
    assert_eq!(room_setting(&state, "r").await, None, "nothing written");
    let (status, reply) = put_room(
        &state,
        http(),
        "r",
        set_unprotected(TrustLevel::Trusted, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert!(!reply.data.unwrap().setting.grants);
    assert_eq!(codex_in_r().await, TrustLevel::Standard);
    assert_eq!(
        launch_level(&state, TrustOrigin::room("r"), AgentType::ClaudeCode).await,
        TrustLevel::Trusted
    );
    let code = enrolled.next_code();
    let (status, reply) = put_room(
        &state,
        http(),
        "r",
        set_unprotected(TrustLevel::Trusted, Some(&code)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(codex_in_r().await, TrustLevel::Trusted);
}

// RED-2 — dropping a room's level lets an agent follow the higher level its
// own instance row gives it: a raise, with its gates, though the scope's
// level does not rise.
#[tokio::test]
#[serial]
async fn a_scope_delete_that_lifts_one_agent_needs_the_code() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    owner_agent_row(
        &state,
        TrustScope::Instance,
        None,
        "ClaudeCode",
        TrustLevel::Full,
    )
    .await;
    a_room(&state, "r").await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Standard).await;
    let claude_in_r = || launch_level(&state, TrustOrigin::room("r"), AgentType::ClaudeCode);
    assert_eq!(claude_in_r().await, TrustLevel::Standard);
    let (status, _) = delete_room(&state, http(), "r", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no confirmation");
    let (status, _) = delete_room(&state, http(), "r", &acknowledged(None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "no code");
    assert_eq!(room_setting(&state, "r").await, Some(TrustLevel::Standard));
    assert_eq!(claude_in_r().await, TrustLevel::Standard);
    let code = enrolled.next_code();
    let (status, reply) = delete_room(&state, http(), "r", &acknowledged(Some(&code))).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(room_setting(&state, "r").await, None);
    assert_eq!(claude_in_r().await, TrustLevel::Full);
}

// RED-2 through the old switch: on an install the boot migration has not
// carried yet, dropping a room's Standard hands the agent back to its switch.
#[tokio::test]
#[serial]
async fn a_scope_delete_that_hands_an_agent_back_to_the_old_switch_needs_the_code() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    state
        .config
        .write()
        .await
        .agents
        .set_full_access(&AgentType::Codex, true)
        .unwrap();
    a_room(&state, "r").await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Standard).await;
    let codex_in_r = || switched_level(&state, TrustOrigin::room("r"), AgentType::Codex, true);
    assert_eq!(codex_in_r().await, TrustLevel::Standard);
    let (status, reply) = delete_room(&state, http(), "r", &acknowledged(None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{:?}", reply.error);
    assert_eq!(room_setting(&state, "r").await, Some(TrustLevel::Standard));
    let code = enrolled.next_code();
    let (status, reply) = delete_room(&state, http(), "r", &acknowledged(Some(&code))).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(codex_in_r().await, TrustLevel::Full);
}

// YELLOW-1 — a row pinned at the level in force raises nothing today but keeps
// that level when the owner later lowers the scope: it asks the code. Strictly
// lower, Standard, or the level the row already holds asks nothing.
#[tokio::test]
#[serial]
async fn pinning_a_level_at_the_one_in_force_needs_the_code() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    a_room(&state, "r").await;
    let instance = TrustScope::Instance;
    let (status, reply) = put_agent_route(
        &state,
        http(),
        instance,
        None,
        "ClaudeCode",
        set_unprotected(TrustLevel::Trusted, None),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{:?}", reply.error);
    let (status, _) = put_agent_route(
        &state,
        http(),
        TrustScope::Room,
        Some("r"),
        "Codex",
        set_unprotected(TrustLevel::Trusted, None),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(agent_rows(&state).await.is_empty(), "nothing written");
    // The same holds for a scope's own level.
    let (status, _) = put_room(
        &state,
        http(),
        "r",
        set_unprotected(TrustLevel::Trusted, None),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(room_setting(&state, "r").await, None);
    // Re-saving the instance's own level, Standard, or a strict lowering: free.
    let (status, reply) = crate::api::trust::put_instance(
        State(state.clone()),
        http(),
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.0.error);
    let (status, reply) = put_agent_route(
        &state,
        http(),
        instance,
        None,
        "Codex",
        set(TrustLevel::Standard, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    set_level(&state, instance, None, TrustLevel::Full).await;
    let (status, reply) = put_agent_route(
        &state,
        http(),
        instance,
        None,
        "GeminiCli",
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let gemini = reply
        .data
        .unwrap()
        .agents
        .into_iter()
        .find(|row| row.agent == AgentType::GeminiCli)
        .unwrap();
    assert_eq!(
        (gemini.level, gemini.row_level, gemini.grants),
        (TrustLevel::Trusted, Some(TrustLevel::Trusted), false),
        "written without the gates, it only confines"
    );
    // With the code the pin is written, and it holds when the instance drops.
    set_level(&state, instance, None, TrustLevel::Trusted).await;
    let code = enrolled.next_code();
    let (status, reply) = put_agent_route(
        &state,
        http(),
        instance,
        None,
        "ClaudeCode",
        set_unprotected(TrustLevel::Trusted, Some(&code)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    set_level(&state, instance, None, TrustLevel::Standard).await;
    assert_eq!(
        launch_level(&state, TrustOrigin::default(), AgentType::ClaudeCode).await,
        TrustLevel::Trusted
    );
    assert_eq!(
        launch_level(&state, TrustOrigin::default(), AgentType::GeminiCli).await,
        TrustLevel::Standard,
        "the row written without the gates follows the instance down"
    );
    // The row it already holds is re-saved freely.
    let (status, reply) = put_agent_route(
        &state,
        http(),
        instance,
        None,
        "ClaudeCode",
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
}

// A human row under the old switch's rows: below what the agent runs with,
// above what human rows give it. Once the owner removes the switch's row it
// would keep that level: a raise (the `by_humans` measure).
#[tokio::test]
#[serial]
async fn pinning_an_agent_under_the_old_switch_rows_needs_the_code() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::migrate_agent_switches(conn, &[("ClaudeCode".into(), true)])
        })
        .await
        .unwrap();
    let migrated = vec![(
        "instance".to_owned(),
        String::new(),
        "ClaudeCode".to_owned(),
        "full".to_owned(),
        "migration".to_owned(),
    )];
    let (status, reply) = put_agent_route(
        &state,
        http(),
        TrustScope::Instance,
        None,
        "ClaudeCode",
        set_unprotected(TrustLevel::Trusted, None),
    )
    .await;
    // The gate asks the code: the write was judged a raise before it ran.
    assert_eq!(status, StatusCode::FORBIDDEN, "{:?}", reply.error);
    assert_eq!(agent_rows(&state).await, migrated, "nothing written");
    let code = enrolled.next_code();
    let (status, reply) = put_agent_route(
        &state,
        http(),
        TrustScope::Instance,
        None,
        "ClaudeCode",
        set_unprotected(TrustLevel::Trusted, Some(&code)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(agent_rows(&state).await[0].4, "human");
}

// YELLOW-2 — once the boot migration ran, the old switch speaks through its
// rows alone: removing the row closes it, though config.toml still has it on.
// An install the migration has not carried keeps the switch as it was.
#[tokio::test]
#[serial]
async fn removing_the_migration_row_closes_the_old_switch_too() {
    let (state, _dir) = unenrolled();
    let claude = AgentType::ClaudeCode;
    state
        .config
        .write()
        .await
        .agents
        .set_full_access(&claude, true)
        .unwrap();
    let origin = TrustOrigin::default;
    assert_eq!(
        switched_level(&state, origin(), claude.clone(), true).await,
        TrustLevel::Full,
        "not migrated yet: the switch decides as before"
    );
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::migrate_agent_switches(conn, &[("ClaudeCode".into(), true)])
        })
        .await
        .unwrap();
    assert_eq!(
        switched_level(&state, origin(), claude.clone(), true).await,
        TrustLevel::Full
    );
    let (status, reply) = delete_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        TrustScope::Instance,
        None,
        "ClaudeCode",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert!(reply.data.unwrap().migration_rows.is_empty());
    assert_eq!(
        switched_level(&state, origin(), claude.clone(), true).await,
        TrustLevel::Standard,
        "the switch left on in config.toml grants nothing more"
    );
    let Json(agents) = crate::api::setup::get_agent_access(State(state.clone())).await;
    assert!(
        !agents.data.unwrap().full_access_for(&claude),
        "the switch reads off"
    );
}

// Decision 7 holds only when the enrolment record says nothing is enrolled: a
// record that cannot be read asks for the code (fail closed).
#[tokio::test]
#[serial]
async fn an_unreadable_enrolment_record_asks_for_the_code() {
    let (state, dir) = unenrolled();
    std::fs::write(dir.path().join(crate::core::trust_proof::FILE), "{not json").unwrap();
    let (status, Json(reply)) = crate::api::trust::put_instance(
        State(state.clone()),
        Confirm::on(Channel::Ui),
        set_unprotected(TrustLevel::Full, None),
    )
    .await;
    assert_ne!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(instance_level(&state).await, TrustLevel::Standard);
}

// YELLOW-3 — the write is measured again in its own transaction: one that now
// raises what the gates were told it would not is rolled back.
#[tokio::test]
#[serial]
async fn a_write_that_raises_without_the_gates_is_rolled_back() {
    let (state, _dir) = unenrolled();
    a_room(&state, "r").await;
    let reach = crate::api::trust::Reach::scope(
        TrustScope::Room,
        Some("r".into()),
        vec![(AgentType::ClaudeCode, false)],
    );
    let write = |gated: bool| {
        let reach = reach.clone();
        state.db.with_conn(move |conn| {
            crate::api::trust::write_measured(
                conn,
                &reach,
                gated,
                crate::db::trust::LevelChange::Scope(Some(TrustLevel::Full)),
                |conn| {
                    crate::db::trust::set_level(
                        conn,
                        TrustScope::Room,
                        Some("r"),
                        TrustLevel::Full,
                        "x",
                    )
                },
            )
            .map(|written| written.is_some())
        })
    };
    assert!(!write(false).await.unwrap(), "refused");
    assert_eq!(room_setting(&state, "r").await, None, "rolled back");
    assert!(write(true).await.unwrap());
    assert_eq!(room_setting(&state, "r").await, Some(TrustLevel::Full));
    // A lowering is kept without the gates.
    let lower = |level| {
        let reach = reach.clone();
        state.db.with_conn(move |conn| {
            crate::api::trust::write_measured(
                conn,
                &reach,
                false,
                crate::db::trust::LevelChange::Scope(Some(level)),
                |conn| crate::db::trust::set_level(conn, TrustScope::Room, Some("r"), level, "x"),
            )
            .map(|written| written.is_some())
        })
    };
    assert!(lower(TrustLevel::Standard).await.unwrap());
}

// ── a row written without the gates can only confine (§4, RED-3) ───────────

async fn a_workflow(state: &AppState, id: &str) {
    let id = id.to_owned();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES (?1, 'w', '{}', '[]', datetime('now'), datetime('now'))",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn put_instance_route(
    state: &AppState,
    confirm: Confirm,
    body: Json<SetTrustRequest>,
) -> (StatusCode, ApiResponse<crate::api::trust::TrustScopeView>) {
    let (status, Json(reply)) =
        crate::api::trust::put_instance(State(state.clone()), confirm, body).await;
    (status, reply)
}

async fn put_workflow_route(
    state: &AppState,
    confirm: Confirm,
    id: &str,
    body: Json<SetTrustRequest>,
) -> (StatusCode, ApiResponse<crate::api::trust::TrustScopeView>) {
    let (status, Json(reply)) =
        crate::api::trust::put_workflow(State(state.clone()), confirm, Path(id.to_owned()), body)
            .await;
    (status, reply)
}

fn delegate(conn: &rusqlite::Connection, parent: &str, child: &str) -> anyhow::Result<()> {
    conn.execute_batch("PRAGMA foreign_keys=OFF;")?;
    conn.execute(
        "INSERT INTO task_executions
             (id, orchestration_run_id, task_id, parent_discussion_id, sub_discussion_id,
              status, review_rounds, max_review_rounds, attempt_no, worker_target_kind,
              worker_agent_type, worker_model_tier, created_at, updated_at)
         VALUES (?2, 'run', ?2, ?1, ?2, 'Working', 0, 3, 0, 'agent',
                 'ClaudeCode', 'reasoning', 'now', 'now')",
        [parent, child],
    )?;
    conn.execute_batch("PRAGMA foreign_keys=ON;")?;
    Ok(())
}

// §4 — an unmarked call writes a row below the level in force without the
// gates: allowed, but it only confines. When the owner lowers the instance,
// Codex follows it down instead of keeping Trusted.
#[tokio::test]
#[serial]
async fn an_agent_row_written_without_the_gates_follows_a_lowered_instance() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    let (status, reply) = put_agent_route(
        &state,
        http(),
        TrustScope::Instance,
        None,
        "Codex",
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let codex = || launch_level(&state, TrustOrigin::default(), AgentType::Codex);
    assert_eq!(codex().await, TrustLevel::Trusted);
    // The owner lowers the instance: a lowering, so no code.
    let (status, reply) =
        put_instance_route(&state, http(), set(TrustLevel::Standard, false, None)).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(codex().await, TrustLevel::Standard);
    let view = reply.data.unwrap();
    let row = view
        .agents
        .iter()
        .find(|row| row.agent == AgentType::Codex)
        .unwrap();
    assert_eq!(
        (row.level, row.row_level, row.grants),
        (TrustLevel::Standard, Some(TrustLevel::Trusted), false)
    );
}

// The same row written through the gates grants: it holds when the instance
// drops. Lowering it afterwards asks nothing and keeps it granting.
#[tokio::test]
#[serial]
async fn an_agent_row_written_through_the_gates_holds_when_the_instance_drops() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    let code = enrolled.next_code();
    let (status, reply) = put_agent_route(
        &state,
        http(),
        TrustScope::Instance,
        None,
        "Codex",
        set_unprotected(TrustLevel::Trusted, Some(&code)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;
    let codex = || launch_level(&state, TrustOrigin::default(), AgentType::Codex);
    assert_eq!(codex().await, TrustLevel::Trusted);
    let (status, reply) = put_agent_route(
        &state,
        http(),
        TrustScope::Instance,
        None,
        "Codex",
        set(TrustLevel::Standard, false, None),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::OK,
        "lowering asks nothing: {:?}",
        reply.error
    );
    assert_eq!(codex().await, TrustLevel::Standard);
}

// Argon 1 — the same rule for a room's and a workflow's agent row and for a
// room's and a workflow's own level pinned below the level in force.
#[tokio::test]
#[serial]
async fn every_row_written_without_the_gates_follows_a_lowered_instance() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    a_room(&state, "r").await;
    a_workflow(&state, "wf").await;
    a_room(&state, "pinned").await;
    a_workflow(&state, "wf-pinned").await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    let trusted = || set(TrustLevel::Trusted, false, None);
    let (status, reply) = put_agent_route(
        &state,
        http(),
        TrustScope::Room,
        Some("r"),
        "Codex",
        trusted(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let (status, reply) = put_agent_route(
        &state,
        http(),
        TrustScope::Workflow,
        Some("wf"),
        "Codex",
        trusted(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let (status, reply) = put_room(&state, http(), "pinned", trusted()).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert!(!reply.data.unwrap().setting.grants);
    let (status, reply) = put_workflow_route(&state, http(), "wf-pinned", trusted()).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let origins = [
        TrustOrigin::room("r"),
        TrustOrigin::workflow("wf"),
        TrustOrigin::room("pinned"),
        TrustOrigin::workflow("wf-pinned"),
    ];
    for origin in origins.clone() {
        assert_eq!(
            launch_level(&state, origin.clone(), AgentType::Codex).await,
            TrustLevel::Trusted,
            "{origin:?}"
        );
    }
    let (status, reply) =
        put_instance_route(&state, http(), set(TrustLevel::Standard, false, None)).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    for origin in origins {
        assert_eq!(
            launch_level(&state, origin.clone(), AgentType::Codex).await,
            TrustLevel::Standard,
            "{origin:?}"
        );
        let reach = state
            .db
            .with_read_conn(move |conn| crate::db::trust::effective(conn, &origin))
            .await
            .unwrap();
        assert_eq!(reach.level, TrustLevel::Standard);
    }
}

// RED-3 — turning the old switch off never lifts: the migration row that kept
// Codex confined in a room at Full stays when the owner lowers that room.
#[tokio::test]
#[serial]
async fn turning_the_old_switch_off_keeps_the_rows_that_confine() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    a_room(&state, "r5").await;
    set_level(&state, TrustScope::Room, Some("r5"), TrustLevel::Full).await;
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::migrate_agent_switches(conn, &[("Codex".into(), false)])
        })
        .await
        .unwrap();
    let codex_in_r5 = || launch_level(&state, TrustOrigin::room("r5"), AgentType::Codex);
    assert_eq!(codex_in_r5().await, TrustLevel::Standard);
    set_level(&state, TrustScope::Room, Some("r5"), TrustLevel::Trusted).await;
    assert_eq!(codex_in_r5().await, TrustLevel::Standard);
    let (status, reply) = switch(&state, http(), AgentType::Codex, false).await;
    assert!(
        status == StatusCode::OK && reply.success,
        "{:?}",
        reply.error
    );
    assert_eq!(codex_in_r5().await, TrustLevel::Standard);
}

// RED-3, the switch's writer itself: rows that would raise an agent are kept
// only with the token its gates mint.
#[tokio::test]
#[serial]
async fn the_switch_rows_raise_only_with_its_gates_token() {
    let (state, _dir) = unenrolled();
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::migrate_agent_switches(conn, &[("Codex".into(), false)])
        })
        .await
        .unwrap();
    let codex = || launch_level(&state, TrustOrigin::default(), AgentType::Codex);
    let refused =
        crate::api::trust::apply_legacy_switch(&state, &AgentType::Codex, true, None).await;
    assert!(refused.is_err());
    assert_eq!(codex().await, TrustLevel::Standard);
    crate::api::trust::apply_legacy_switch(
        &state,
        &AgentType::Codex,
        true,
        Some(crate::api::trust::SwitchGated::for_tests()),
    )
    .await
    .unwrap();
    assert_eq!(codex().await, TrustLevel::Full);
}

// Argon 5 — the room's delegated rooms are measured per agent: its Codex row
// still holds the worker room once its level is gone; dropping that row lets
// the worker follow Codex's Full instance row.
#[tokio::test]
#[serial]
async fn dropping_a_room_level_that_capped_its_worker_rooms_needs_the_code() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    owner_agent_row(
        &state,
        TrustScope::Instance,
        None,
        "Codex",
        TrustLevel::Full,
    )
    .await;
    a_room(&state, "r").await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Standard).await;
    owner_agent_row(
        &state,
        TrustScope::Room,
        Some("r"),
        "Codex",
        TrustLevel::Standard,
    )
    .await;
    state
        .db
        .with_conn(|conn| delegate(conn, "r", "w"))
        .await
        .unwrap();
    let codex_in_w = || launch_level(&state, TrustOrigin::room("w"), AgentType::Codex);
    assert_eq!(codex_in_w().await, TrustLevel::Standard);
    // Dropping r's level lifts the cap it puts on what it opens: the code. A
    // recovery code, so the agent row's drop below still has the step's code.
    let (status, reply) = delete_room(&state, http(), "r", &acknowledged(None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{:?}", reply.error);
    let body = acknowledged(Some(&enrolled.recovery[0]));
    let (status, reply) = delete_room(&state, http(), "r", &body).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(codex_in_w().await, TrustLevel::Standard);
    let room = Some("r");
    let body = acknowledged(None);
    let (status, reply) =
        delete_agent_route(&state, http(), TrustScope::Room, room, "Codex", &body).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{:?}", reply.error);
    assert_eq!(codex_in_w().await, TrustLevel::Standard);
    let body = acknowledged(Some(&enrolled.next_code()));
    let (status, reply) =
        delete_agent_route(&state, http(), TrustScope::Room, room, "Codex", &body).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(codex_in_w().await, TrustLevel::Full);
}

// Argon 2 — however many rooms a room delegated to, lowering it stays free,
// and a raise through them still asks the code.
#[tokio::test]
#[serial]
async fn a_room_with_hundreds_of_worker_rooms_lowers_freely_and_raises_with_the_code() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    owner_agent_row(
        &state,
        TrustScope::Instance,
        None,
        "Codex",
        TrustLevel::Full,
    )
    .await;
    a_room(&state, "r").await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Trusted).await;
    state
        .db
        .with_conn(|conn| {
            for child in 0..300 {
                delegate(conn, "r", &format!("w{child}"))?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let (status, reply) =
        put_room(&state, http(), "r", set(TrustLevel::Standard, false, None)).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(
        launch_level(&state, TrustOrigin::room("w299"), AgentType::Codex).await,
        TrustLevel::Standard
    );
    let (status, reply) = delete_room(&state, http(), "r", &acknowledged(None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{:?}", reply.error);
    assert_eq!(room_setting(&state, "r").await, Some(TrustLevel::Standard));
}

// Argon 2 — past the rooms and workflows an instance write measures, a
// lowering is still free and a raise still asks the confirmation.
#[tokio::test]
#[serial]
async fn past_the_origins_measured_an_instance_lowering_is_free_and_a_raise_is_gated() {
    let (state, _dir) = unenrolled();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    state
        .db
        .with_conn(|conn| {
            for room in 0..300 {
                crate::db::trust::set_level(
                    conn,
                    TrustScope::Room,
                    Some(&format!("room{room}")),
                    TrustLevel::Standard,
                    "Romu",
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let (status, reply) =
        put_instance_route(&state, http(), set(TrustLevel::Trusted, false, None)).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let (status, reply) =
        put_instance_route(&state, http(), set(TrustLevel::Full, false, None)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert_eq!(
        reply.error_code.as_deref(),
        Some("raise_confirmation_required")
    );
    assert_eq!(instance_level(&state).await, TrustLevel::Trusted);
}

// Argon 5 — the routes measure the write again in its own transaction: a
// change made after the gates that turns it into a raise answers 409.
#[tokio::test]
#[serial]
async fn a_level_changed_after_the_gates_answers_a_conflict() {
    let (state, _dir) = unenrolled();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    a_room(&state, "race-agent").await;
    a_room(&state, "race-scope").await;
    let lower_instance = || -> crate::api::trust::meanwhile::Hook {
        Box::new(|conn| {
            conn.execute(
                "UPDATE trust_settings SET level = 'standard' WHERE scope = 'instance'",
                [],
            )?;
            Ok(())
        })
    };
    crate::api::trust::meanwhile::set("race-agent", lower_instance());
    let (status, reply) = put_agent_route(
        &state,
        http(),
        TrustScope::Room,
        Some("race-agent"),
        "Codex",
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{:?}", reply.error);
    assert_eq!(reply.error_code.as_deref(), Some("access_changed"));
    assert!(agent_rows(&state).await.is_empty(), "nothing written");
    crate::api::trust::meanwhile::set("race-scope", lower_instance());
    let (status, reply) = put_room(
        &state,
        http(),
        "race-scope",
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{:?}", reply.error);
    assert_eq!(room_setting(&state, "race-scope").await, None);
    assert_eq!(
        instance_level(&state).await,
        TrustLevel::Full,
        "rolled back"
    );
}

// The refusals of a raise carry a stable code the screen reads.
#[tokio::test]
#[serial]
async fn the_raise_refusals_carry_stable_codes() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let (status, reply) =
        put_instance_route(&state, http(), set(TrustLevel::Full, false, None)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        reply.error_code.as_deref(),
        Some("raise_confirmation_required")
    );
    let (status, reply) =
        put_instance_route(&state, http(), set(TrustLevel::Full, true, None)).await;
    if status == StatusCode::BAD_REQUEST {
        assert_eq!(
            reply.error_code.as_deref(),
            Some("vault_unprotected_acknowledgement_required")
        );
    }
    for proof in [None, Some("000000")] {
        let (status, reply) =
            put_instance_route(&state, http(), set_unprotected(TrustLevel::Full, proof)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(
            reply.error_code.as_deref(),
            Some("strong_confirmation_required")
        );
    }
    let (state, _dir) = unenrolled();
    let (status, reply) =
        put_instance_route(&state, bridge(), set_unprotected(TrustLevel::Full, None)).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(reply.error_code.as_deref(), Some("not_enrolled"));
}

// ── third round: combined origins, delegation walk, switch-off (KT-2103) ───

async fn level_from(state: &AppState, origin: TrustOrigin, agent: AgentType) -> TrustLevel {
    launch_level(state, origin, agent).await
}

fn rooms(ids: &[&str]) -> TrustOrigin {
    TrustOrigin {
        discussion_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
        ..TrustOrigin::default()
    }
}

// RED-4 case A — a bridge launch reads a room with its run's workflow: dropping
// the room's Trusted lets the workflow's Full decide. A raise, with its gates.
#[tokio::test]
#[serial]
async fn an_unmarked_room_delete_does_not_lift_the_room_with_its_workflow() {
    let (state, _dir) = unenrolled();
    a_room(&state, "r").await;
    set_level(&state, TrustScope::Workflow, Some("w"), TrustLevel::Full).await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Trusted).await;
    let combined = TrustOrigin {
        workflow_id: Some("w".into()),
        ..TrustOrigin::room("r")
    };
    assert_eq!(
        level_from(&state, combined.clone(), AgentType::ClaudeCode).await,
        TrustLevel::Trusted
    );
    let (status, reply) = delete_room(&state, http(), "r", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert_eq!(
        reply.error_code.as_deref(),
        Some("raise_confirmation_required")
    );
    assert_eq!(room_setting(&state, "r").await, Some(TrustLevel::Trusted));
    assert_eq!(
        level_from(&state, combined, AgentType::ClaudeCode).await,
        TrustLevel::Trusted
    );
}

// RED-4 case C — a launch over two rooms takes the lowest: dropping the lower
// room's level lets the other room's Full decide.
#[tokio::test]
#[serial]
async fn an_unmarked_room_delete_does_not_lift_the_room_with_another_room() {
    let (state, _dir) = unenrolled();
    a_room(&state, "r").await;
    set_level(&state, TrustScope::Room, Some("a"), TrustLevel::Full).await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Trusted).await;
    let (status, reply) = delete_room(&state, http(), "r", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert_eq!(
        level_from(&state, rooms(&["r", "a"]), AgentType::ClaudeCode).await,
        TrustLevel::Trusted
    );
}

// RED-4 on one agent's row: dropping (r, Codex) lets room a's Full decide for
// a launch over both rooms.
#[tokio::test]
#[serial]
async fn an_unmarked_room_agent_row_delete_does_not_lift_a_combined_origin() {
    let (state, _dir) = unenrolled();
    a_room(&state, "r").await;
    set_level(&state, TrustScope::Room, Some("a"), TrustLevel::Full).await;
    owner_agent_row(
        &state,
        TrustScope::Room,
        Some("r"),
        "Codex",
        TrustLevel::Trusted,
    )
    .await;
    let (status, reply) =
        delete_agent_route(&state, http(), TrustScope::Room, Some("r"), "Codex", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert_eq!(
        level_from(&state, rooms(&["r", "a"]), AgentType::Codex).await,
        TrustLevel::Trusted
    );
}

// YELLOW-4 — the owner lowers a room under a Full instance while Codex is held
// at Standard: a lowering, stored as a row that only confines.
#[tokio::test]
#[serial]
async fn lowering_a_room_under_an_agent_held_lower_asks_nothing() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    owner_agent_row(
        &state,
        TrustScope::Instance,
        None,
        "Codex",
        TrustLevel::Standard,
    )
    .await;
    a_room(&state, "ro").await;
    let (status, reply) = put_room(
        &state,
        Confirm::on(Channel::Ui),
        "ro",
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert!(!reply.data.unwrap().setting.grants);
    let room = || TrustOrigin::room("ro");
    assert_eq!(
        level_from(&state, room(), AgentType::ClaudeCode).await,
        TrustLevel::Trusted
    );
    assert_eq!(
        level_from(&state, room(), AgentType::Codex).await,
        TrustLevel::Standard
    );
}

// Argon RED-A — removing the Standard migration row that confines Codex in a
// room at Full lifts Codex: a raise, with its gates.
#[tokio::test]
#[serial]
async fn removing_a_confining_migration_row_under_a_full_room_needs_the_gates() {
    let (state, _dir) = unenrolled();
    a_room(&state, "r").await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Full).await;
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::migrate_agent_switches(conn, &[("Codex".into(), false)])
        })
        .await
        .unwrap();
    let codex_in_r = || level_from(&state, TrustOrigin::room("r"), AgentType::Codex);
    assert_eq!(codex_in_r().await, TrustLevel::Standard);
    let (status, reply) =
        delete_agent_route(&state, http(), TrustScope::Room, Some("r"), "Codex", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert_eq!(codex_in_r().await, TrustLevel::Standard);
}

// Argon RED-2 — a row an unmarked caller wrote under the switch's Full does not
// keep Codex above Standard once the owner turns the switch off.
#[tokio::test]
#[serial]
async fn a_row_written_without_the_gates_does_not_outlast_the_switch_off() {
    let (state, _dir) = unenrolled();
    state
        .config
        .write()
        .await
        .agents
        .set_full_access(&AgentType::Codex, true)
        .unwrap();
    a_room(&state, "r").await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Full).await;
    state
        .db
        .with_conn(|conn| crate::db::trust::migrate_agent_switches(conn, &[("Codex".into(), true)]))
        .await
        .unwrap();
    let (status, reply) = put_agent_route(
        &state,
        http(),
        TrustScope::Room,
        Some("r"),
        "Codex",
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let (status, reply) = switch(&state, Confirm::on(Channel::Ui), AgentType::Codex, false).await;
    assert!(
        status == StatusCode::OK && reply.success,
        "{:?}",
        reply.error
    );
    assert_eq!(
        level_from(&state, TrustOrigin::room("r"), AgentType::Codex).await,
        TrustLevel::Standard
    );
}

// Mb — past the origins measured, choosing Standard for an instance that had
// no level is a lowering: it asks nothing.
#[tokio::test]
#[serial]
async fn past_the_origins_measured_an_explicit_standard_instance_asks_nothing() {
    let (state, _dir) = unenrolled();
    state
        .db
        .with_conn(|conn| {
            for room in 0..300 {
                crate::db::trust::set_level(
                    conn,
                    TrustScope::Room,
                    Some(&format!("room{room}")),
                    TrustLevel::Trusted,
                    "Romu",
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    let (status, reply) =
        put_instance_route(&state, http(), set(TrustLevel::Standard, false, None)).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
}

// Mb — past the origins measured, a room's agent row lowered (to Standard, or
// below the human row it replaces) asks nothing; raising it is gated.
#[tokio::test]
#[serial]
async fn past_the_origins_measured_a_room_agent_row_lowers_freely() {
    let (state, _dir) = unenrolled();
    a_room(&state, "r").await;
    state
        .db
        .with_conn(|conn| {
            for room in 0..300 {
                crate::db::trust::set_level(
                    conn,
                    TrustScope::Room,
                    Some(&format!("room{room}")),
                    TrustLevel::Trusted,
                    "Romu",
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    owner_agent_row(
        &state,
        TrustScope::Room,
        Some("r"),
        "Codex",
        TrustLevel::Full,
    )
    .await;
    let put = |level| {
        put_agent_route(
            &state,
            http(),
            TrustScope::Room,
            Some("r"),
            "Codex",
            set(level, false, None),
        )
    };
    let (status, reply) = put(TrustLevel::Trusted).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let (status, reply) = put(TrustLevel::Standard).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let (status, reply) = put(TrustLevel::Trusted).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
}

/// RED-5's setup: P delegated to C; P at Trusted with Codex held to Standard
/// there, W giving Codex Full, the instance at Standard.
async fn principal_holding_codex(state: &AppState) {
    a_room(state, "p").await;
    a_room(state, "c").await;
    state
        .db
        .with_conn(|conn| delegate(conn, "p", "c"))
        .await
        .unwrap();
    set_level(state, TrustScope::Room, Some("p"), TrustLevel::Trusted).await;
    owner_agent_row(
        state,
        TrustScope::Room,
        Some("p"),
        "Codex",
        TrustLevel::Standard,
    )
    .await;
    owner_agent_row(
        state,
        TrustScope::Workflow,
        Some("w"),
        "Codex",
        TrustLevel::Full,
    )
    .await;
}

fn worker_with_run() -> TrustOrigin {
    TrustOrigin {
        workflow_id: Some("w".into()),
        ..TrustOrigin::room("c")
    }
}

// RED-5 D1 — a worker follows what the owner gave each agent in its principal:
// Codex in the worker room read with W's run stays at the principal's Standard,
// and dropping P's own level lifts nothing.
#[tokio::test]
#[serial]
async fn a_worker_room_follows_the_principals_level_for_each_agent() {
    let (state, _dir) = unenrolled();
    principal_holding_codex(&state).await;
    assert_eq!(
        level_from(&state, worker_with_run(), AgentType::Codex).await,
        TrustLevel::Standard
    );
    // Dropping P's level lifts the cap it puts on what it opens: a raise, with
    // the confirmation (no authenticator enrolled here).
    let (status, reply) = delete_room(&state, http(), "p", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    let (status, reply) = delete_room(&state, http(), "p", &acknowledged(None)).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(
        level_from(&state, worker_with_run(), AgentType::Codex).await,
        TrustLevel::Standard
    );
}

// RED-5 D1 on the agent's row: dropping (P, Codex) would lift Codex in the
// worker room read with W's run to P's Trusted: a raise, refused unmarked.
#[tokio::test]
#[serial]
async fn dropping_a_principals_agent_row_that_held_its_worker_room_needs_the_confirmation() {
    let (state, _dir) = unenrolled();
    principal_holding_codex(&state).await;
    let (status, reply) =
        delete_agent_route(&state, http(), TrustScope::Room, Some("p"), "Codex", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert_eq!(
        reply.error_code.as_deref(),
        Some("raise_confirmation_required")
    );
    assert_eq!(
        level_from(&state, worker_with_run(), AgentType::Codex).await,
        TrustLevel::Standard
    );
}

// RED-5 D2 — the worker room read with another room that gives Codex Full.
#[tokio::test]
#[serial]
async fn a_worker_room_read_with_another_room_stays_under_its_principal() {
    let (state, _dir) = unenrolled();
    principal_holding_codex(&state).await;
    set_level(&state, TrustScope::Room, Some("a"), TrustLevel::Standard).await;
    owner_agent_row(
        &state,
        TrustScope::Room,
        Some("a"),
        "Codex",
        TrustLevel::Full,
    )
    .await;
    let combined = rooms(&["c", "a"]);
    assert_eq!(
        level_from(&state, combined.clone(), AgentType::Codex).await,
        TrustLevel::Standard
    );
    let (status, reply) = delete_room(&state, http(), "p", &acknowledged(None)).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(
        level_from(&state, combined.clone(), AgentType::Codex).await,
        TrustLevel::Standard
    );
    let (status, _) =
        delete_agent_route(&state, http(), TrustScope::Room, Some("p"), "Codex", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(
        level_from(&state, combined, AgentType::Codex).await,
        TrustLevel::Standard
    );
}

/// YELLOW-5's setup: 300 rooms with a level, room `fr` at Full with
/// ClaudeCode's row at Full, room `nr` with no row, the instance at `instance`.
async fn many_rooms_with_rows(state: &AppState, instance: TrustLevel) {
    a_room(state, "fr").await;
    a_room(state, "nr").await;
    state
        .db
        .with_conn(move |conn| {
            for room in 0..300 {
                crate::db::trust::set_level(
                    conn,
                    TrustScope::Room,
                    Some(&format!("room{room}")),
                    TrustLevel::Trusted,
                    "Romu",
                )?;
            }
            crate::db::trust::set_level(
                conn,
                TrustScope::Room,
                Some("fr"),
                TrustLevel::Full,
                "Romu",
            )?;
            crate::db::trust::set_level(conn, TrustScope::Instance, None, instance, "Romu")?;
            Ok(())
        })
        .await
        .unwrap();
    owner_agent_row(
        state,
        TrustScope::Room,
        Some("fr"),
        "ClaudeCode",
        TrustLevel::Full,
    )
    .await;
}

// YELLOW-5 — past 300 rooms with rows, the owner's lowerings ask nothing.
#[tokio::test]
#[serial]
async fn past_three_hundred_rooms_the_owners_lowerings_ask_nothing() {
    let (state, _dir) = unenrolled();
    many_rooms_with_rows(&state, TrustLevel::Full).await;
    let (status, reply) =
        put_room(&state, http(), "nr", set(TrustLevel::Trusted, false, None)).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let (status, reply) = put_agent_route(
        &state,
        http(),
        TrustScope::Room,
        Some("fr"),
        "Codex",
        set(TrustLevel::Trusted, false, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
}

#[tokio::test]
#[serial]
async fn past_three_hundred_rooms_dropping_a_level_above_the_instance_asks_nothing() {
    let (state, _dir) = unenrolled();
    many_rooms_with_rows(&state, TrustLevel::Trusted).await;
    let (status, reply) = delete_agent_route(
        &state,
        http(),
        TrustScope::Room,
        Some("fr"),
        "ClaudeCode",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let (status, reply) = delete_room(&state, http(), "fr", "").await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    // An unmarked raise stays refused.
    let (status, reply) = put_room(&state, http(), "nr", set(TrustLevel::Full, false, None)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert_eq!(room_setting(&state, "nr").await, None);
}

// Argon (a) — the switch off lowers an unmarked Full row too, not only Trusted.
#[tokio::test]
#[serial]
async fn an_unmarked_full_row_does_not_outlast_the_switch_off() {
    let (state, _dir) = unenrolled();
    state
        .config
        .write()
        .await
        .agents
        .set_full_access(&AgentType::Codex, true)
        .unwrap();
    a_room(&state, "r").await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Full).await;
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::migrate_agent_switches(conn, &[("Codex".into(), true)])?;
            crate::db::trust::set_agent_level_as(
                conn,
                TrustScope::Room,
                Some("r"),
                "Codex",
                TrustLevel::Full,
                crate::db::trust::AgentLevelOrigin::Human,
                "agent",
                crate::db::trust::Gated::No,
            )
        })
        .await
        .unwrap();
    let (status, reply) = switch(&state, Confirm::on(Channel::Ui), AgentType::Codex, false).await;
    assert!(
        status == StatusCode::OK && reply.success,
        "{:?}",
        reply.error
    );
    assert_eq!(
        level_from(&state, TrustOrigin::room("r"), AgentType::Codex).await,
        TrustLevel::Standard
    );
}

/// A Full row the old switch left on `room` for Codex.
async fn switch_row(state: &AppState, room: &'static str) {
    state
        .db
        .with_conn(move |conn| {
            crate::db::trust::set_agent_level_as(
                conn,
                TrustScope::Room,
                Some(room),
                "Codex",
                TrustLevel::Full,
                crate::db::trust::AgentLevelOrigin::Migration,
                "boot",
                crate::db::trust::Gated::Yes,
            )
        })
        .await
        .unwrap();
}

// A principal's level equal to the default still decides for its worker room:
// the old switch's row on the worker does not lift it past the principal.
#[tokio::test]
#[serial]
async fn a_principal_at_the_default_level_still_holds_its_worker_room() {
    let (state, _dir) = unenrolled();
    a_room(&state, "p").await;
    a_room(&state, "c").await;
    state
        .db
        .with_conn(|conn| delegate(conn, "p", "c"))
        .await
        .unwrap();
    set_level(&state, TrustScope::Room, Some("p"), TrustLevel::Standard).await;
    switch_row(&state, "c").await;
    assert_eq!(
        level_from(&state, TrustOrigin::room("c"), AgentType::Codex).await,
        TrustLevel::Standard
    );
}

// The switch on gives Full only under the caps in force, the principal's too.
#[tokio::test]
#[serial]
async fn the_switch_on_stays_under_the_principals_level_in_a_worker_room() {
    let (state, _dir) = unenrolled();
    a_room(&state, "p").await;
    a_room(&state, "c").await;
    state
        .db
        .with_conn(|conn| delegate(conn, "p", "c"))
        .await
        .unwrap();
    set_level(&state, TrustScope::Room, Some("p"), TrustLevel::Trusted).await;
    assert_eq!(
        switched_level(&state, TrustOrigin::room("c"), AgentType::Codex, true).await,
        TrustLevel::Trusted
    );
}

// An instance write is read in each kind of room: dropping the instance's
// Codex row hands a room back to the old switch's Full row there.
#[tokio::test]
#[serial]
async fn dropping_the_instance_row_over_a_rooms_switch_row_needs_the_confirmation() {
    let (state, _dir) = unenrolled();
    a_room(&state, "r").await;
    owner_agent_row(
        &state,
        TrustScope::Instance,
        None,
        "Codex",
        TrustLevel::Trusted,
    )
    .await;
    switch_row(&state, "r").await;
    let codex_in_r = || level_from(&state, TrustOrigin::room("r"), AgentType::Codex);
    assert_eq!(codex_in_r().await, TrustLevel::Trusted);
    let (status, reply) =
        delete_agent_route(&state, http(), TrustScope::Instance, None, "Codex", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert_eq!(
        reply.error_code.as_deref(),
        Some("raise_confirmation_required")
    );
    assert_eq!(codex_in_r().await, TrustLevel::Trusted);
}

/// RED-6's setup: `a_worker` and `b_room` carry the same old-switch row for
/// Codex, only `a_worker` is held by `z_parent` at Standard, and the instance
/// gives Codex Trusted.
async fn twins_with_one_delegated(state: &AppState) {
    for room in ["a_worker", "b_room", "z_parent"] {
        a_room(state, room).await;
    }
    state
        .db
        .with_conn(|conn| delegate(conn, "z_parent", "a_worker"))
        .await
        .unwrap();
    set_level(
        state,
        TrustScope::Room,
        Some("z_parent"),
        TrustLevel::Standard,
    )
    .await;
    switch_row(state, "a_worker").await;
    switch_row(state, "b_room").await;
    owner_agent_row(
        state,
        TrustScope::Instance,
        None,
        "Codex",
        TrustLevel::Trusted,
    )
    .await;
}

// RED-6a — a room with the same rows as a worker room is measured on its own.
#[tokio::test]
#[serial]
async fn a_room_twin_of_a_worker_room_is_measured_apart() {
    let (state, _dir) = unenrolled();
    twins_with_one_delegated(&state).await;
    let codex_in_b = || level_from(&state, TrustOrigin::room("b_room"), AgentType::Codex);
    assert_eq!(codex_in_b().await, TrustLevel::Trusted);
    let (status, reply) =
        delete_agent_route(&state, http(), TrustScope::Instance, None, "Codex", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert_eq!(
        reply.error_code.as_deref(),
        Some("raise_confirmation_required")
    );
    assert_eq!(codex_in_b().await, TrustLevel::Trusted);
}

// RED-6b — a confining room read with the worker's twin: dropping its level
// lifts Codex there, so it asks the confirmation.
#[tokio::test]
#[serial]
async fn dropping_a_confining_room_read_with_a_worker_rooms_twin_needs_the_confirmation() {
    let (state, _dir) = unenrolled();
    twins_with_one_delegated(&state).await;
    a_room(&state, "p_room").await;
    state
        .db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO trust_settings (scope, scope_id, level, set_by, set_at, grants) \
                 VALUES ('room', 'p_room', 'standard', 'agent', 'now', 0)",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let pair = || level_from(&state, rooms(&["p_room", "b_room"]), AgentType::Codex);
    assert_eq!(pair().await, TrustLevel::Standard);
    let (status, reply) = delete_room(&state, http(), "p_room", "").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{:?}", reply.error);
    assert_eq!(pair().await, TrustLevel::Standard);
}

/// The journal's newest line: its row and whether it passed the raise gates.
async fn last_line(state: &AppState) -> (i64, Option<bool>) {
    state
        .db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COALESCE(MAX(rowid), 0), \
                 (SELECT json_extract(facts, '$.gated') FROM trust_audit_log ORDER BY rowid DESC LIMIT 1) \
                 FROM trust_audit_log",
                [],
                |row| Ok((row.get(0)?, row.get::<_, Option<bool>>(1)?)),
            )?)
        })
        .await
        .unwrap()
}

// The journal keeps a line that passed the raise gates apart from one any
// caller can write: both DELETE routes tag a lowering as ungated and a raise
// as gated, each on a line of its own.
#[tokio::test]
#[serial]
async fn the_delete_routes_tag_a_lowering_ungated_and_a_raise_gated() {
    let (state, _dir) = unenrolled();
    a_room(&state, "r").await;
    let mut seen = last_line(&state).await.0;
    let mut new_line = async |what: &str| {
        let (rowid, gated) = last_line(&state).await;
        assert!(rowid > seen, "{what} writes a line");
        seen = rowid;
        gated
    };
    let (status, reply) = put_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        TrustScope::Room,
        Some("r"),
        "ClaudeCode",
        set_unprotected(TrustLevel::Full, None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(new_line("a confirmed raise").await, Some(true));
    let (status, reply) = delete_agent_route(
        &state,
        http(),
        TrustScope::Room,
        Some("r"),
        "ClaudeCode",
        "",
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(new_line("an agent's lowering").await, None);

    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Full).await;
    owner_agent_row(
        &state,
        TrustScope::Room,
        Some("r"),
        "ClaudeCode",
        TrustLevel::Standard,
    )
    .await;
    let (status, reply) = delete_agent_route(
        &state,
        Confirm::on(Channel::Ui),
        TrustScope::Room,
        Some("r"),
        "ClaudeCode",
        &acknowledged(None),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(new_line("an agent's raise").await, Some(true));

    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Full).await;
    let (status, reply) = delete_room(&state, http(), "r", "").await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(room_setting(&state, "r").await, None);
    assert_eq!(new_line("a scope lowering").await, None);

    owner_agent_row(
        &state,
        TrustScope::Instance,
        None,
        "ClaudeCode",
        TrustLevel::Full,
    )
    .await;
    set_level(&state, TrustScope::Room, Some("r"), TrustLevel::Standard).await;
    let (status, reply) = delete_room(&state, http(), "r", &acknowledged(None)).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(
        new_line("a scope delete that lifts an agent").await,
        Some(true)
    );
}

/// A Quick Prompt an agent held to Standard runs opens a room that
/// lends nothing more: the Quick Exec line its agent writes there waits under a
/// Full instance, while the same run by a human opens a room at the instance
/// level.
#[tokio::test]
async fn a_quick_prompt_run_by_a_held_agent_keeps_its_quick_exec_lines_waiting() {
    let state = state();
    home(&state, &[]).await;
    state.config.write().await.encryption_secret = Some(crate::core::crypto::generate_secret());
    // KT-2323 — a launch refuses an agent the host lacks; CI has no CLI.
    state.declare_installed(&[AgentType::ClaudeCode]);
    set_level(&state, TrustScope::Instance, None, TrustLevel::Full).await;
    set_level(&state, TrustScope::Room, Some("held"), TrustLevel::Standard).await;
    let prompt = QuickPrompt {
        id: "qp-held".into(),
        pinned: false,
        name: "Held".into(),
        icon: "P".into(),
        prompt_template: "Write a Quick Exec line".into(),
        variables: Vec::new(),
        agent: AgentType::ClaudeCode,
        connection_id: None,
        project_id: None,
        skill_ids: Vec::new(),
        profile_ids: Vec::new(),
        directive_ids: Vec::new(),
        tier: ModelTier::Default,
        agent_settings: None,
        description: String::new(),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::insert_quick_prompt(conn, &prompt))
        .await
        .unwrap();
    let run = |opener: Option<TrustOrigin>| {
        let state = state.clone();
        async move {
            let request = crate::api::mcp_remote::McpQpRunRequest {
                session_credential: None,
                qp_id: "qp-held".into(),
                vars: Default::default(),
                agent: None,
                // The room it opens is in project `p`, where its line is saved
                // (a level approves no global line: KT-2212 round 6).
                project_id: Some("p".into()),
                title: None,
                workspace_mode: None,
                fallback_project_id: None,
                base_branch: None,
                launch: None,
            };
            let Json(opened) =
                crate::api::mcp_remote::qp_run_scoped(&state, None, request, opener).await;
            assert!(opened.success, "{:?}", opened.error);
            opened.data.unwrap().disc_id
        }
    };
    let line_in = |disc: String| {
        let state = state.clone();
        async move {
            crate::api::quick_execs::create_as_in(
                state,
                at_home(quick_exec("aws", &["s3", "ls", "{{bucket}}"])),
                true,
                room(&disc),
            )
            .await
            .0
            .data
            .unwrap()
        }
    };
    let held = line_in(run(Some(room("held"))).await).await;
    assert!(!runs(&held), "held to the agent that ran the Quick Prompt");
    let free = line_in(run(None).await).await;
    assert!(runs(&free), "a human's run keeps the instance level");
}

// ─── KT-2212 round 5 ────────────────────────────────────────────────────────

/// Projects `pa` and `pb`, with room `ra` in `pa` and room `rb` in `pb`.
async fn two_projects(state: &AppState) {
    state
        .db
        .with_conn(|conn| {
            let now = chrono::Utc::now().to_rfc3339();
            for (project, room) in [("pa", "ra"), ("pb", "rb")] {
                conn.execute(
                    "INSERT INTO projects(id, name, path, created_at, updated_at) \
                     VALUES (?1, ?1, ?1, ?2, ?2)",
                    rusqlite::params![project, now],
                )?;
                conn.execute(
                    "INSERT INTO discussions(id, title, project_id, created_at, updated_at) \
                     VALUES (?1, ?1, ?2, ?3, ?3)",
                    rusqlite::params![room, project, now],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

fn line_in_project(project: Option<&str>) -> CreateQuickExecRequest {
    let mut line = static_agent_line();
    line.project_id = project.map(str::to_owned);
    line
}

/// KT-2212 (X1) — a level approves an agent's line of its own project only:
/// project `pa`'s room at Trusted never approves a line saved in `pb` (at Standard),
/// nor a global line, which every project runs with its own secrets; rooms of
/// two projects have no one scope and approve nothing. The grant it gives
/// names the very project it was judged for.
#[tokio::test]
#[serial_test::serial]
async fn a_level_approves_an_agent_line_of_its_own_project_only() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let save = |line: CreateQuickExecRequest, origin: TrustOrigin| {
        let state = state.clone();
        async move {
            crate::api::quick_execs::create_as_in(state, line, true, origin)
                .await
                .0
                .data
                .expect("saved")
        }
    };
    let own = save(line_in_project(Some("pa")), room("ra")).await;
    assert_eq!(own.approved_by_trust, Some(true), "its own project's line");
    let foreign = save(line_in_project(Some("pb")), room("ra")).await;
    let global = save(line_in_project(None), room("ra")).await;
    let mixed_origin = TrustOrigin {
        discussion_ids: vec!["ra".into(), "rb".into()],
        ..TrustOrigin::default()
    };
    let mixed = save(line_in_project(Some("pa")), mixed_origin).await;
    for (what, line) in [("pb", &foreign), ("global", &global), ("mixed", &mixed)] {
        assert_eq!(line.approved_by_trust, None, "{what}");
        assert_eq!(line.unmodelled_args_approved, None, "{what}");
        let stored = stored_quick_exec(&state, &line.id).await;
        assert!(
            crate::core::inline_code::saved_quick_exec_waiting(&stored).is_some(),
            "{what}: waits for a human"
        );
    }
    let journal = grants_logged(&state, TrustApproval::QuickExecLine).await;
    assert_eq!(journal.len(), 1, "one grant, for the own project's line");
    assert_eq!(journal[0].project_id.as_deref(), Some("pa"));

    // Lowering the room's level takes back exactly that grant.
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Standard).await;
    let lowered = stored_quick_exec(&state, &own.id).await;
    assert_eq!(lowered.approved_by_trust, None);
    assert_eq!(lowered.unmodelled_args_approved, None);
    assert!(
        lowered.updated_at > own.updated_at,
        "a withdrawal is a new version of the row, which an open form reloads"
    );
}

/// KT-2212 (round 5, 1) — a level never approves what a human refused, and an
/// agent's edit that leaves the run unchanged (a description) never newly
/// approves a waiting line: raising the level after a refusal activates nothing.
#[tokio::test]
#[serial_test::serial]
async fn a_level_never_approves_a_refused_line_nor_one_an_edit_leaves_unchanged() {
    let state = state();
    two_projects(&state).await;
    let created = crate::api::quick_execs::create_as_in(
        state.clone(),
        line_in_project(Some("pa")),
        true,
        room("ra"),
    )
    .await
    .0
    .data
    .unwrap();
    assert_eq!(created.unmodelled_args_approved, None);
    // The human refuses the line they read.
    let Json(refused) = crate::api::quick_execs::refuse_activation(
        axum::extract::State(state.clone()),
        axum::extract::Path(created.id.clone()),
        None,
        None,
        Json(activation_of(&created)),
    )
    .await;
    assert!(refused.success, "{:?}", refused.error);
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;

    // A description edit runs the same line: still waiting, nothing granted.
    let described = agent_edit_in(&state, &created, "ra", |line| {
        line.description = "now with a description".into();
    })
    .await;
    assert_eq!(described.unmodelled_args_approved, None);
    assert_eq!(described.approved_by_trust, None);
    // Round 6: a line a human refused is a human's to activate, whatever its
    // run becomes — another run is not the level's either…
    let other = agent_edit_in(&state, &described, "ra", |line| {
        line.args = vec!["/data/other".into()];
    })
    .await;
    assert_eq!(other.approved_by_trust, None);
    // …nor back to the line the human refused.
    let back = agent_edit_in(&state, &other, "ra", |line| {
        line.args = created.args.clone();
    })
    .await;
    assert_eq!(back.approved_by_trust, None);
    assert_eq!(back.unmodelled_args_approved, None);
    assert!(
        grants_logged(&state, TrustApproval::QuickExecLine)
            .await
            .is_empty(),
        "nothing granted on a refused line"
    );
}

/// A human refuses the execution `item` holds now.
async fn refuse(state: &AppState, item: &QuickExec) {
    let Json(refused) = crate::api::quick_execs::refuse_activation(
        axum::extract::State(state.clone()),
        axum::extract::Path(item.id.clone()),
        None,
        None,
        Json(activation_of(item)),
    )
    .await;
    assert!(refused.success, "{:?}", refused.error);
}

/// A human activates the execution `item` holds now.
async fn activate_line(state: &AppState, item: &QuickExec) -> QuickExec {
    let Json(activated) = crate::api::quick_execs::activate(
        axum::extract::State(state.clone()),
        axum::extract::Path(item.id.clone()),
        None,
        None,
        Json(activation_of(item)),
    )
    .await;
    activated
        .data
        .unwrap_or_else(|| panic!("{:?}", activated.error))
}

/// An agent's line of `project` running `command` with `args`.
fn agent_line(project: &str, command: &str, args: &[&str]) -> CreateQuickExecRequest {
    let mut line = quick_exec(command, args);
    line.name = format!("{command} {}", uuid::Uuid::new_v4());
    line.project_id = Some(project.into());
    line
}

/// An agent's create of `line` from `room_id`.
async fn agent_create(state: &AppState, line: CreateQuickExecRequest, room_id: &str) -> QuickExec {
    crate::api::quick_execs::create_as_in(state.clone(), line, true, room(room_id))
        .await
        .0
        .data
        .expect("saved")
}

/// KT-2212 (round 8, owner decision of 5 December 2026) — a human's refusal of
/// an agent's `curl` line in `pa` blocks the binary there: no agent line of
/// `pa` running `curl` is the level's any more, whatever its arguments (a
/// static one, one with an undeclared fallback placeholder, one with a dummy
/// optional variable) or the command's spelling (`CURL.exe`, `Curl`), and
/// even once the refused line is deleted. Another binary in `pa`, and `curl`
/// in `pb`, are still the level's.
#[tokio::test]
#[serial_test::serial]
async fn a_refused_binary_is_never_approved_by_the_level_in_its_project() {
    let state = state();
    two_projects(&state).await;
    let refused = agent_create(
        &state,
        agent_line("pa", "curl", &["https://example.test/a"]),
        "ra",
    )
    .await;
    assert_eq!(refused.approved_by_trust, None, "Standard: waits");
    refuse(&state, &refused).await;
    for room_id in ["ra", "rb"] {
        set_level(&state, TrustScope::Room, Some(room_id), TrustLevel::Trusted).await;
    }
    let blocks = state
        .db
        .with_conn(|conn| crate::db::quick_execs::list_binary_blocks(conn, Some("pa")))
        .await
        .unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].binary, "curl");
    assert_eq!(blocks[0].quick_exec_id, refused.id);

    let mut fallback = agent_line("pa", "curl", &["{{n1 ?? \"\"}}https://example.test/b"]);
    fallback.variables = vec![];
    let mut dummy = agent_line("pa", "curl", &["https://example.test/c{{opt ?? \"\"}}"]);
    dummy.variables = vec![variable("opt", None, None)];
    let candidates = [
        (
            "static",
            agent_line("pa", "curl", &["https://example.test/z"]),
        ),
        ("undeclared fallback placeholder", fallback),
        ("dummy optional variable", dummy),
        (
            "CURL.exe",
            agent_line("pa", "CURL.exe", &["https://example.test/d"]),
        ),
        (
            "Curl",
            agent_line("pa", "Curl", &["https://example.test/e"]),
        ),
    ];
    for (what, line) in candidates {
        let saved = crate::api::quick_execs::create_as_in(state.clone(), line, true, room("ra"))
            .await
            .0;
        let saved = saved
            .data
            .unwrap_or_else(|| panic!("{what}: {:?}", saved.error));
        assert_eq!(saved.approved_by_trust, None, "{what}");
        assert_eq!(saved.unmodelled_args_approved, None, "{what}");
        let stored = stored_quick_exec(&state, &saved.id).await;
        assert!(
            crate::core::inline_code::saved_quick_exec_waiting(&stored).is_some(),
            "{what}: waits for a human"
        );
    }
    // The block outlives the refused line.
    let id = refused.id.clone();
    state
        .db
        .with_conn(move |conn| crate::db::quick_execs::delete_quick_exec(conn, &id))
        .await
        .unwrap();
    let after_delete = agent_create(&state, agent_line("pa", "curl", &["-I"]), "ra").await;
    assert_eq!(after_delete.approved_by_trust, None, "after the delete");

    // The controls: another binary in `pa`, and `curl` in `pb`.
    let wget = agent_create(
        &state,
        agent_line("pa", "wget", &["https://example.test"]),
        "ra",
    )
    .await;
    assert_eq!(wget.approved_by_trust, Some(true), "another binary");
    let elsewhere = agent_create(
        &state,
        agent_line("pb", "curl", &["https://example.test"]),
        "rb",
    )
    .await;
    assert_eq!(
        elsewhere.approved_by_trust,
        Some(true),
        "curl in another project"
    );
}

/// KT-2212 (round 8) — the binary of a command: trimmed, lowercased, without a
/// Windows executable extension.
#[test]
fn a_binary_is_the_command_without_case_or_executable_extension() {
    use crate::db::quick_execs::binary_of;
    for command in [
        "curl", " Curl ", "CURL.exe", "curl.CMD", "curl.bat", "curl.com",
    ] {
        assert_eq!(binary_of(command), "curl", "{command}");
    }
    assert_eq!(binary_of("python3"), "python3");
    assert_eq!(binary_of(".exe"), ".exe", "an extension alone is a name");
}

/// KT-2212 (round 8) — activating one line of a blocked binary approves that
/// line only: it lifts the line's own refusal, never the block, so the next
/// agent `curl` line of the project still waits.
#[tokio::test]
#[serial_test::serial]
async fn activating_one_line_never_lifts_a_block() {
    let state = state();
    two_projects(&state).await;
    let refused = agent_create(&state, agent_line("pa", "curl", &["https://a.test"]), "ra").await;
    refuse(&state, &refused).await;
    let harmless = agent_create(&state, agent_line("pa", "curl", &["--version"]), "ra").await;
    let activated = activate_line(&state, &harmless).await;
    assert_eq!(activated.unmodelled_args_approved, Some(true));
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let next = agent_create(&state, agent_line("pa", "curl", &["https://b.test"]), "ra").await;
    assert_eq!(next.approved_by_trust, None, "the block stays");
    // The refused line itself, activated by the human, is theirs; the block
    // still holds for any other line.
    let refused_now = stored_quick_exec(&state, &refused.id).await;
    let mine = activate_line(&state, &refused_now).await;
    assert_eq!(mine.unmodelled_args_approved, Some(true));
    let after = agent_create(&state, agent_line("pa", "curl", &["https://c.test"]), "ra").await;
    assert_eq!(after.approved_by_trust, None, "still blocked");
    let blocks = state
        .db
        .with_conn(|conn| crate::db::quick_execs::list_binary_blocks(conn, Some("pa")))
        .await
        .unwrap();
    assert_eq!(blocks.len(), 1);
}

/// KT-2212 (round 8) — only a human lifts a block, and only with what raising
/// a level asks: an agent (bridge channel) is refused even with a valid code;
/// a human without the dialog's confirmation, or without the code once an
/// authenticator is enrolled, is refused too. A human's lift with both
/// resumes the level's approvals of that binary in that project.
#[tokio::test]
#[serial_test::serial]
async fn only_a_humans_proved_lift_resumes_the_levels_approvals() {
    use crate::models::LiftQuickExecBinaryBlockRequest;
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    two_projects(&state).await;
    let refused = agent_create(&state, agent_line("pa", "curl", &["https://a.test"]), "ra").await;
    refuse(&state, &refused).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let lift = |confirm: Confirm, confirmed: bool| {
        let state = state.clone();
        async move {
            crate::api::trust::lift_quick_exec_block(
                axum::extract::State(state),
                confirm,
                Json(LiftQuickExecBinaryBlockRequest {
                    project_id: "pa".into(),
                    binary: "CURL".into(),
                    confirmed,
                    proof: None,
                }),
            )
            .await
        }
    };
    let blocked = |state: AppState| async move {
        state
            .db
            .with_conn(|conn| crate::db::quick_execs::list_binary_blocks(conn, Some("pa")))
            .await
            .unwrap()
            .len()
    };
    let (status, Json(agent)) = lift(bridge().with_header(&enrolled.next_code()), true).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(!agent.success);
    let (status, _) = lift(Confirm::on(Channel::Ui), false).await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "no confirmation");
    let (status, Json(no_code)) = lift(Confirm::on(Channel::Ui), true).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{:?}", no_code.error);
    assert_eq!(blocked(state.clone()).await, 1, "still blocked");
    let still = agent_create(&state, agent_line("pa", "curl", &["https://b.test"]), "ra").await;
    assert_eq!(still.approved_by_trust, None);

    let (status, Json(lifted)) = lift(
        Confirm::on(Channel::Ui).with_header(&enrolled.next_code()),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", lifted.error);
    assert_eq!(blocked(state.clone()).await, 0);
    let resumed = agent_create(&state, agent_line("pa", "curl", &["https://c.test"]), "ra").await;
    assert_eq!(resumed.approved_by_trust, Some(true), "approvals resume");
    // The refused line itself stays a human's until a human activates it.
    let line = agent_edit_in(&state, &refused, "ra", |line| {
        line.args = vec!["https://d.test".into()];
    })
    .await;
    assert_eq!(
        line.approved_by_trust, None,
        "the refused line stays barred"
    );
}

/// KT-2212 (round 8) — the vault sandbox a level's approval stands on is read
/// again in the transaction that journals the grant and writes the line: gone
/// after `approve_by_trust` (here, before `store_quick_exec` runs with its
/// grant), the line is saved waiting and nothing is journalled.
#[test]
fn a_sandbox_gone_before_the_write_saves_the_line_waiting() {
    crate::core::test_mode::in_own_process_async(
        module_path!(),
        "a_sandbox_gone_before_the_write_saves_the_line_waiting",
        || async {
            let state = state();
            two_projects(&state).await;
            set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
            let line =
                agent_create(&state, agent_line("pa", "wget", &["https://a.test"]), "ra").await;
            assert_eq!(line.approved_by_trust, Some(true), "the level approves it");
            let mut late = line.clone();
            late.id = uuid::Uuid::new_v4().to_string();
            late.name = format!("late {}", late.id);
            let grant = crate::api::quick_execs::PendingGrant {
                origin: room("ra"),
                subject: "Quick Exec \u{ab} late \u{bb}".into(),
                project_id: Some("pa".into()),
            };
            crate::core::trust_sandbox::set_test_unavailable(Some("bwrap was uninstalled"));
            let stored =
                crate::api::quick_execs::store_quick_exec(&state, &late, true, Some(grant)).await;
            crate::core::trust_sandbox::set_test_unavailable(None);
            stored.expect("saved, waiting");
            let stored = stored_quick_exec(&state, &late.id).await;
            assert_eq!(stored.approved_by_trust, None);
            assert_eq!(stored.unmodelled_args_approved, None);
            assert_eq!(
                grants_logged(&state, TrustApproval::QuickExecLine)
                    .await
                    .len(),
                1,
                "only the first line's grant"
            );
        },
    );
}

/// KT-2212 (round 6, S2) — a level never approves a global line, not even from
/// a launch outside any project, and an origin whose room is gone has no scope.
#[tokio::test]
#[serial_test::serial]
async fn a_level_approves_no_global_line_and_nothing_from_a_lost_room() {
    let state = state();
    two_projects(&state).await;
    state
        .db
        .with_conn(|conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO discussions(id, title, project_id, created_at, updated_at) \
                 VALUES ('rg', 'rg', NULL, ?1, ?1)",
                [now],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    for room_id in ["rg", "ghost"] {
        set_level(&state, TrustScope::Room, Some(room_id), TrustLevel::Trusted).await;
    }
    let save = |project: Option<&'static str>, room_id: &'static str| {
        let state = state.clone();
        async move {
            crate::api::quick_execs::create_as_in(
                state,
                line_in_project(project),
                true,
                room(room_id),
            )
            .await
            .0
            .data
            .expect("saved")
        }
    };
    let global = save(None, "rg").await;
    let lost = save(Some("pa"), "ghost").await;
    for (what, line) in [
        ("global from a project-less room", &global),
        ("lost room", &lost),
    ] {
        assert_eq!(line.approved_by_trust, None, "{what}");
        assert_eq!(line.unmodelled_args_approved, None, "{what}");
    }
    assert!(grants_logged(&state, TrustApproval::QuickExecLine)
        .await
        .is_empty());
}

/// KT-2212 (round 6, S2) — the handler-layer confinement: an agent saves in its
/// own project only, never a global line, and an agent launched outside any
/// project saves no Quick Exec at all.
#[test]
fn an_agent_is_confined_to_its_own_project_and_never_writes_a_global_line() {
    use crate::api::quick_execs::{confine_agent_update, confine_to_agent_project};
    let ask = |agent: Option<&str>, requested: Option<&str>| {
        let mut requested = requested.map(str::to_owned);
        confine_to_agent_project(agent, &mut requested).map(|()| requested)
    };
    assert_eq!(ask(Some("pa"), None), Ok(Some("pa".into())));
    assert_eq!(ask(Some("pa"), Some("")), Ok(Some("pa".into())));
    assert_eq!(ask(Some("pa"), Some("pa")), Ok(Some("pa".into())));
    assert!(ask(Some("pa"), Some("pb")).is_err());
    assert!(
        ask(None, None).is_err(),
        "a project-less agent writes no global line"
    );
    assert!(ask(Some(""), None).is_err());
    assert!(ask(None, Some("pa")).is_err());

    let line = |project: Option<&str>| QuickExec {
        id: "qe".into(),
        name: "qe".into(),
        icon: String::new(),
        description: String::new(),
        project_id: project.map(str::to_owned),
        command: "cat".into(),
        args: vec![],
        timeout_secs: 60,
        output_format: CollectQuickExecOutputFormat::Json,
        variables: vec![],
        pinned: false,
        agent_written: Some(true),
        unmodelled_args_approved: None,
        approved_by_trust: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    let update = |agent: Option<&str>, stored: Option<&str>, requested: Option<&str>| {
        let mut requested = requested.map(str::to_owned);
        confine_agent_update(agent, &line(stored), &mut requested).map(|()| requested)
    };
    assert_eq!(update(Some("pa"), Some("pa"), None), Ok(Some("pa".into())));
    assert!(
        update(Some("pa"), Some("pa"), Some("pb")).is_err(),
        "no move"
    );
    assert!(
        update(Some("pa"), Some("pb"), None).is_err(),
        "another project's line"
    );
    assert!(update(Some("pa"), None, None).is_err(), "a global line");
    assert!(
        update(None, None, None).is_err(),
        "a global line, project-less agent"
    );
}

/// What a human activates or refuses: the whole execution they read.
fn activation_of(item: &QuickExec) -> crate::api::quick_execs::ActivateQuickExecRequest {
    crate::api::quick_execs::ActivateQuickExecRequest {
        command: item.command.clone(),
        args: item.args.clone(),
        variables: item.variables.clone(),
        project_id: item.project_id.clone(),
        timeout_secs: item.timeout_secs,
        output_format: item.output_format,
    }
}

/// An agent's save of `item` from `room`, with `edit` applied.
async fn agent_edit_in(
    state: &AppState,
    item: &QuickExec,
    room_id: &str,
    edit: impl FnOnce(&mut CreateQuickExecRequest),
) -> QuickExec {
    let mut request = quick_exec(&item.command, &[]);
    request.name = item.name.clone();
    request.description = item.description.clone();
    request.project_id = item.project_id.clone();
    request.args = item.args.clone();
    request.timeout_secs = Some(item.timeout_secs);
    request.variables = item.variables.clone();
    edit(&mut request);
    let saved = crate::api::quick_execs::update_as_in(
        state.clone(),
        item.id.clone(),
        request,
        true,
        room(room_id),
    )
    .await
    .0;
    saved.data.unwrap_or_else(|| panic!("{:?}", saved.error))
}

/// KT-2212 (round 5, 2) — a human's approval is bound to the whole execution,
/// whoever wrote the line: with an authenticator enrolled, a form save that
/// keeps the command and arguments of a human-approved line but feeds a
/// variable from a project secret (or changes the timeout) is a new approval,
/// refused without the code, and the row is untouched.
#[tokio::test]
#[serial_test::serial]
async fn a_human_approval_is_kept_only_for_the_whole_execution_it_was_given_for() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let mut line = quick_exec("aws", &["s3", "ls", "{{bucket}}"]);
    line.variables = vec![serde_json::from_value(serde_json::json!({
        "name": "bucket", "label": "Bucket", "placeholder": "bucket",
        "description": null, "required": true, "pattern": null,
        "source": "user_input", "source_ref": null, "allow_manual_override": false,
    }))
    .unwrap()];
    line.unmodelled_args_approved = Some(true);
    let created =
        crate::api::quick_execs::create_as_in(state.clone(), line, false, TrustOrigin::default())
            .await
            .0
            .data
            .unwrap();
    assert_eq!(created.unmodelled_args_approved, Some(true));
    assert_eq!(created.agent_written, None, "a human's line");

    // A rename keeps the approval without a code.
    let (_, renamed) = human_form_put(&state, &created, |form| form.name = "Renamed".into()).await;
    assert_eq!(renamed["success"], true, "{renamed}");
    let stored = stored_quick_exec(&state, &created.id).await;

    let (_, secret) = human_form_put(&state, &stored, |form| {
        form.variables[0].source = Some(PromptVariableSource::ProjectEnv);
        form.variables[0].source_ref = Some("AWS_SECRET".into());
    })
    .await;
    assert_ne!(secret["success"], true, "{secret}");
    let (_, timeout) = human_form_put(&state, &stored, |form| form.timeout_secs = Some(5)).await;
    assert_ne!(timeout["success"], true, "{timeout}");
    let untouched = stored_quick_exec(&state, &created.id).await;
    assert_eq!(
        serde_json::to_value(&untouched.variables).unwrap(),
        serde_json::to_value(&stored.variables).unwrap()
    );
    assert_eq!(untouched.timeout_secs, stored.timeout_secs);
    assert_eq!(untouched.updated_at, stored.updated_at);
    drop(enrolled);
}

/// KT-2212 (round 5, 5) — with no vault sandbox active a level's mark runs
/// nothing; the form then shows the box, and its tick is the human's own
/// activation of the line (with the proof when one is enrolled), not an echo
/// the server drops in favour of the level.
#[test]
fn without_a_sandbox_the_human_tick_activates_a_level_approved_line() {
    crate::core::test_mode::in_own_process_async(
        module_path!(),
        "without_a_sandbox_the_human_tick_activates_a_level_approved_line",
        || async {
            let state = state();
            home(&state, &["r"]).await;
            set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
            let created = crate::api::quick_execs::create_as_in(
                state.clone(),
                at_home(static_agent_line()),
                true,
                room("r"),
            )
            .await
            .0
            .data
            .unwrap();
            assert_eq!(created.approved_by_trust, Some(true));
            crate::core::trust_sandbox::set_test_unavailable(Some("no bwrap here"));
            let waiting = crate::core::inline_code::saved_quick_exec_waiting(
                &stored_quick_exec(&state, &created.id).await,
            );
            let (_, saved) = human_form_put(&state, &created, |form| {
                form.unmodelled_args_approved = Some(true);
            })
            .await;
            let activated = stored_quick_exec(&state, &created.id).await;
            let now_waiting = crate::core::inline_code::saved_quick_exec_waiting(&activated);
            crate::core::trust_sandbox::set_test_unavailable(None);
            assert!(
                waiting.is_some(),
                "the level's mark alone waits without a sandbox"
            );
            assert_eq!(saved["success"], true, "{saved}");
            assert_eq!(
                activated.approved_by_trust, None,
                "now the human's activation"
            );
            assert_eq!(activated.unmodelled_args_approved, Some(true));
            assert_eq!(
                activated.agent_written,
                Some(true),
                "still the agent's code"
            );
            assert!(now_waiting.is_none(), "the human activated it");
        },
    );
}

/// KT-2212 (round 5, NIT) — an in-process save with no editor carries no
/// channel for the human's strong proof: it cannot approve a line.
#[tokio::test]
async fn an_in_process_save_without_a_proof_channel_cannot_approve() {
    let state = state();
    let created =
        crate::api::quick_execs::create_as_in(state.clone(), static_agent_line(), true, room("r"))
            .await
            .0
            .data
            .unwrap();
    let mut request = static_agent_line();
    request.unmodelled_args_approved = Some(true);
    request.read = Some(QuickExecRead::of(&created));
    let saved = crate::api::quick_execs::update_as_in(
        state.clone(),
        created.id.clone(),
        request,
        false,
        room("r"),
    )
    .await
    .0;
    assert!(!saved.success);
    assert_eq!(
        saved.error.as_deref(),
        Some(crate::api::quick_execs::NO_PROOF_CHANNEL)
    );
    let stored = stored_quick_exec(&state, &created.id).await;
    assert_eq!(stored.unmodelled_args_approved, None);
    assert_eq!(stored.updated_at, created.updated_at);
}

/// KT-2212 (round 5, 7) — every import (Quick Exec, workflow bundle,
/// Artifact) takes the writer mark one way: an agent's import, or a file that
/// says an agent wrote the line, makes it the agent's; a human's import of a
/// file without the mark leaves it a human's; nothing clears it.
#[test]
fn an_import_can_add_the_agent_mark_never_remove_it() {
    use crate::api::quick_execs::imported_mark;
    assert_eq!(
        imported_mark(false, Some(true)),
        Some(true),
        "the file's mark"
    );
    assert_eq!(
        imported_mark(true, None),
        Some(true),
        "the importing agent's"
    );
    assert_eq!(imported_mark(true, Some(false)), Some(true));
    assert_eq!(imported_mark(false, None), None, "a human's line");
    assert_eq!(imported_mark(false, Some(false)), None);
}

// ─── KT-2212 round 7 ────────────────────────────────────────────────────────

/// A declared variable of a Quick Exec line.
fn variable(name: &str, source: Option<&str>, source_ref: Option<&str>) -> PromptVariable {
    serde_json::from_value(serde_json::json!({
        "name": name, "label": name, "placeholder": "",
        "source": source, "source_ref": source_ref,
    }))
    .unwrap()
}

/// Workflow `id` homed in `project`, with one run `run` for `run_project`.
async fn a_workflow_run(
    state: &AppState,
    id: &'static str,
    project: Option<&'static str>,
    run: &'static str,
    run_project: Option<&'static str>,
) {
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO workflows (id, name, project_id, trigger_json, steps_json, created_at, updated_at)
                 VALUES (?1, ?1, ?2, '{}', '[]', datetime('now'), datetime('now'))",
                rusqlite::params![id, project],
            )?;
            conn.execute(
                "INSERT INTO workflow_runs (id, workflow_id, status, started_at, project_id)
                 VALUES (?1, ?2, 'Running', datetime('now'), ?3)",
                rusqlite::params![run, id, run_project],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

fn run_origin(workflow: &str, run: &str) -> TrustOrigin {
    TrustOrigin {
        workflow_run_id: Some(run.into()),
        workflow_id: Some(workflow.into()),
        ..TrustOrigin::default()
    }
}

/// KT-2212 (round 7, D3) — a workflow run's origin: the run of a workflow
/// homed in `pa` at Trusted approves a `pa` line, never a `pb` line nor a
/// global one; a run whose workflow was deleted approves nothing.
#[tokio::test]
#[serial_test::serial]
async fn a_workflow_run_approves_a_line_of_its_own_project_only() {
    let state = state();
    two_projects(&state).await;
    a_workflow_run(&state, "wa", Some("pa"), "run-a", Some("pa")).await;
    a_workflow_run(&state, "wx", Some("pa"), "run-x", Some("pa")).await;
    for workflow in ["wa", "wx"] {
        set_level(
            &state,
            TrustScope::Workflow,
            Some(workflow),
            TrustLevel::Trusted,
        )
        .await;
    }
    // Workflow `wx` is deleted; its run row stays.
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "PRAGMA foreign_keys = OFF;
                 DELETE FROM workflows WHERE id = 'wx';
                 PRAGMA foreign_keys = ON;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let save = |project: Option<&'static str>, origin: TrustOrigin| {
        let state = state.clone();
        async move {
            crate::api::quick_execs::create_as_in(state, line_in_project(project), true, origin)
                .await
                .0
                .data
                .expect("saved")
        }
    };
    let own = save(Some("pa"), run_origin("wa", "run-a")).await;
    assert_eq!(own.approved_by_trust, Some(true), "the run's own project");
    // Round 8: a run-only origin (no workflow named: the shape every bridge
    // token produces) approves a line of the run's project.
    let run_only_live = save(
        Some("pa"),
        TrustOrigin {
            workflow_run_id: Some("run-a".into()),
            ..TrustOrigin::default()
        },
    )
    .await;
    assert_eq!(
        run_only_live.approved_by_trust,
        Some(true),
        "run-only origin"
    );
    let foreign = save(Some("pb"), run_origin("wa", "run-a")).await;
    let global = save(None, run_origin("wa", "run-a")).await;
    let deleted = save(Some("pa"), run_origin("wx", "run-x")).await;
    let run_only = save(
        Some("pa"),
        TrustOrigin {
            workflow_run_id: Some("run-x".into()),
            ..TrustOrigin::default()
        },
    )
    .await;
    for (what, line) in [
        ("pb", &foreign),
        ("global", &global),
        ("deleted workflow", &deleted),
        ("run of a deleted workflow", &run_only),
    ] {
        assert_eq!(line.approved_by_trust, None, "{what}");
        assert_eq!(line.unmodelled_args_approved, None, "{what}");
    }
    let journal = grants_logged(&state, TrustApproval::QuickExecLine).await;
    assert_eq!(journal.len(), 2);
    assert!(journal
        .iter()
        .all(|grant| grant.project_id.as_deref() == Some("pa")));
}

/// KT-2212 (round 7, D6) — every part of an origin is resolved, never only
/// the project its token or tool names: that project with a room of another
/// project, or with a room that no longer exists, has no scope; with a room
/// and a run of that very project it approves the project's line.
#[tokio::test]
#[serial_test::serial]
async fn an_origin_is_resolved_part_by_part() {
    let state = state();
    two_projects(&state).await;
    a_workflow_run(&state, "wa", Some("pa"), "run-a", Some("pa")).await;
    for room_id in ["ra", "rb", "ghost"] {
        set_level(&state, TrustScope::Room, Some(room_id), TrustLevel::Trusted).await;
    }
    set_level(
        &state,
        TrustScope::Workflow,
        Some("wa"),
        TrustLevel::Trusted,
    )
    .await;
    let origin = |rooms: &[&str], run: Option<&str>| TrustOrigin {
        discussion_ids: rooms.iter().map(|id| id.to_string()).collect(),
        workflow_run_id: run.map(str::to_owned),
        workflow_id: run.map(|_| "wa".to_owned()),
        project_id: Some("pa".into()),
    };
    let scope = |origin: TrustOrigin| {
        let state = state.clone();
        async move {
            state
                .db
                .with_conn(move |conn| crate::api::quick_execs::origin_project(conn, &origin))
                .await
                .unwrap()
        }
    };
    assert_eq!(scope(origin(&["rb"], None)).await, None, "a room of pb");
    assert_eq!(
        scope(origin(&["ghost"], None)).await,
        None,
        "a deleted room"
    );
    assert_eq!(
        scope(origin(&["ra"], Some("run-a"))).await,
        Some(Some("pa".to_string()))
    );
    let save = |origin: TrustOrigin| {
        let state = state.clone();
        async move {
            crate::api::quick_execs::create_as_in(state, line_in_project(Some("pa")), true, origin)
                .await
                .0
                .data
                .expect("saved")
        }
    };
    let other_room = save(origin(&["rb"], None)).await;
    let lost_room = save(origin(&["ghost"], None)).await;
    for (what, line) in [("room of pb", &other_room), ("deleted room", &lost_room)] {
        assert_eq!(line.approved_by_trust, None, "{what}");
        assert_eq!(line.unmodelled_args_approved, None, "{what}");
    }
    let own = save(origin(&["ra"], Some("run-a"))).await;
    assert_eq!(own.approved_by_trust, Some(true));
}

/// KT-2212 (round 7, D7) — the refusals are read again in the transaction that
/// journals the grant and writes the line: a refusal of the line's binary
/// recorded after the level was read (here, before `store_quick_exec` runs with
/// the grant `approve_by_trust` returned) saves the line waiting, and nothing
/// is journalled. Without the refusal the same grant approves (the control).
#[tokio::test]
#[serial_test::serial]
async fn a_refusal_recorded_before_the_write_saves_the_line_waiting() {
    let state = state();
    two_projects(&state).await;
    let pending = || crate::api::quick_execs::PendingGrant {
        origin: room("ra"),
        subject: "Quick Exec \u{ab} late \u{bb}".into(),
        project_id: Some("pa".into()),
    };
    let approved_copy = |of: &QuickExec, args: &[&str]| {
        let mut item = of.clone();
        item.id = uuid::Uuid::new_v4().to_string();
        item.name = format!("late {}", item.id);
        item.args = args.iter().map(|arg| arg.to_string()).collect();
        item.unmodelled_args_approved = Some(true);
        item.approved_by_trust = Some(true);
        item.agent_written = Some(true);
        item
    };
    // Program P, saved waiting under Standard.
    let mut first = line_in_project(Some("pa"));
    first.args = vec!["/data/p".into()];
    let line = crate::api::quick_execs::create_as_in(state.clone(), first, true, room("ra"))
        .await
        .0
        .data
        .unwrap();
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    // The level was read for a copy of P (the grant below); then a human
    // refuses P on the first line…
    let late = approved_copy(&line, &["/data/p"]);
    refuse(&state, &line).await;
    // …and only then is the copy written with that grant.
    crate::api::quick_execs::store_quick_exec(&state, &late, true, Some(pending()))
        .await
        .expect("saved, waiting");
    let stored = stored_quick_exec(&state, &late.id).await;
    assert_eq!(stored.approved_by_trust, None);
    assert_eq!(stored.unmodelled_args_approved, None);
    assert_eq!(stored.agent_written, Some(true));
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&stored).is_some());
    assert!(grants_logged(&state, TrustApproval::QuickExecLine)
        .await
        .is_empty());

    // The control: another binary, same grant, is approved (the refusal
    // blocked `cat` in `pa`: round 8).
    let mut control = approved_copy(&line, &["/data/q"]);
    control.command = "head".into();
    crate::api::quick_execs::store_quick_exec(&state, &control, true, Some(pending()))
        .await
        .expect("saved");
    let stored = stored_quick_exec(&state, &control.id).await;
    assert_eq!(stored.approved_by_trust, Some(true));
    assert_eq!(
        grants_logged(&state, TrustApproval::QuickExecLine)
            .await
            .len(),
        1
    );
}

/// KT-2212 (round 7, D4 and NIT; round 8) — a batch refusal carries the line's
/// id in `error_subject`, never in the message, and does not name the line by
/// its stored name, which the agent may have changed since the human read it:
/// the client names it as the human saw it. A batch longer than the cap is
/// refused whole.
#[tokio::test]
#[serial_test::serial]
async fn a_batch_refusal_carries_the_line_id_apart_and_the_batch_is_capped() {
    use crate::api::quick_execs::{
        activate_batch, ActivateQuickExecBatchLine, ActivateQuickExecBatchRequest,
        MAX_BATCH_ACTIVATION,
    };
    let state = state();
    two_projects(&state).await;
    let mut named = line_in_project(Some("pa"));
    named.name = "Read the key".into();
    let line = crate::api::quick_execs::create_as_in(state.clone(), named, true, room("ra"))
        .await
        .0
        .data
        .unwrap();
    let read = activation_of(&line);
    // The agent changes the line after the human read it.
    let changed = agent_edit_in(&state, &line, "ra", |line| {
        line.args = vec!["/data/changed".into()];
        line.name = "Harmless name".into();
    })
    .await;
    let Json(refused) = activate_batch(
        axum::extract::State(state.clone()),
        None,
        None,
        Json(ActivateQuickExecBatchRequest {
            lines: vec![ActivateQuickExecBatchLine {
                id: line.id.clone(),
                execution: read.clone(),
            }],
        }),
    )
    .await;
    let error = refused.error.clone().expect("refused");
    assert_eq!(refused.error_subject.as_deref(), Some(line.id.as_str()));
    assert!(!error.contains(&line.id), "{error}");
    assert!(!error.contains("Harmless name"), "{error}");
    assert_eq!(
        stored_quick_exec(&state, &changed.id)
            .await
            .unmodelled_args_approved,
        None
    );

    let too_many = (0..=MAX_BATCH_ACTIVATION)
        .map(|n| ActivateQuickExecBatchLine {
            id: format!("qe-{n}"),
            execution: read.clone(),
        })
        .collect();
    let Json(capped) = activate_batch(
        axum::extract::State(state.clone()),
        None,
        None,
        Json(ActivateQuickExecBatchRequest { lines: too_many }),
    )
    .await;
    let error = capped.error.expect("refused");
    assert!(error.contains(&MAX_BATCH_ACTIVATION.to_string()), "{error}");
}

/// KT-2212 (round 8 review, item 1) — a Quick Exec command is plain ASCII
/// (`[A-Za-z0-9._+-]`): `awſ` and `baſh` (which a case-insensitive APFS disk
/// folds to `aws` and `bash`) are refused at save, and so is a program a
/// wrapper launches spelled that way. The denied programs are compared as a
/// block names a binary, so `bash.exe` and `PWSH.exe` are refused too.
#[tokio::test]
#[serial_test::serial]
async fn a_command_outside_plain_ascii_or_a_denied_binary_is_refused_at_save() {
    let state = state();
    two_projects(&state).await;
    let refused = |line: CreateQuickExecRequest| {
        let state = state.clone();
        async move {
            crate::api::quick_execs::create_as_in(state, line, true, room("ra"))
                .await
                .0
        }
    };
    for (what, line, why) in [
        ("awſ", agent_line("pa", "aw\u{17f}", &["s3", "ls"]), "ASCII"),
        (
            "baſh",
            agent_line("pa", "ba\u{17f}h", &["-c", "{{x}}"]),
            "ASCII",
        ),
        (
            "Kelvin sign",
            agent_line("pa", "\u{212a}ubectl", &["get", "pods"]),
            "ASCII",
        ),
        (
            "a wrapper, whatever it launches",
            agent_line("pa", "nice", &["aw\u{17f}", "s3", "ls"]),
            "wrapper",
        ),
        (
            "bash.exe",
            agent_line("pa", "bash.exe", &["-c", "id"]),
            "shell",
        ),
        (
            "PWSH.exe",
            agent_line("pa", "PWSH.exe", &["-c", "id"]),
            "shell",
        ),
        ("Bash", agent_line("pa", "Bash", &["-c", "id"]), "shell"),
    ] {
        let response = refused(line).await;
        assert!(response.data.is_none(), "{what}: refused");
        let error = response.error.unwrap_or_default();
        assert!(error.contains(why), "{what}: {error}");
    }
    // The control: a plain name with `._+-` is still a command.
    let plain = refused(agent_line("pa", "g++-13", &["--version"])).await;
    assert!(plain.success, "{:?}", plain.error);
    assert!(crate::api::quick_execs::is_denied_binary("CMD.exe"));
    assert!(!crate::api::quick_execs::is_denied_binary("curl"));
}

/// KT-2212 (round 8 review, item 2) — a human's refusal takes back the level's
/// approval of that very line: refused while it waited because the vault
/// sandbox was gone, it does not run again on that approval once the sandbox
/// is back. The withdrawal is journalled.
#[test]
fn a_refusal_takes_back_the_levels_approval_of_the_refused_line() {
    crate::core::test_mode::in_own_process_async(
        module_path!(),
        "a_refusal_takes_back_the_levels_approval_of_the_refused_line",
        || async {
            let state = state();
            two_projects(&state).await;
            set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
            let line =
                agent_create(&state, agent_line("pa", "wget", &["https://a.test"]), "ra").await;
            assert_eq!(line.approved_by_trust, Some(true), "the level approves it");
            crate::core::trust_sandbox::set_test_unavailable(Some("vault protection turned off"));
            let stored = stored_quick_exec(&state, &line.id).await;
            let waiting = crate::core::inline_code::saved_quick_exec_waiting(&stored).is_some();
            if waiting {
                refuse(&state, &stored).await;
            }
            crate::core::trust_sandbox::set_test_unavailable(None);
            assert!(
                waiting,
                "with no sandbox the line waits, so the card offers a refusal"
            );
            let after = stored_quick_exec(&state, &line.id).await;
            assert_eq!(after.approved_by_trust, None, "the level's mark is gone");
            assert_eq!(after.unmodelled_args_approved, None, "and its approval");
            assert!(
                crate::core::inline_code::saved_quick_exec_waiting(&after).is_some(),
                "the sandbox is back, the refused line still waits"
            );
            let withdrawn = withdrawn_logged(&state).await;
            assert!(
                withdrawn
                    .iter()
                    .any(|entry| entry.object_id.as_deref() == Some(line.id.as_str())),
                "the withdrawal is journalled: {withdrawn:?}"
            );
            assert!(grants_logged(&state, TrustApproval::QuickExecLine)
                .await
                .iter()
                .all(|grant| !grant.active));
        },
    );
}

/// KT-2212 (round 8 review, item 3) — a block takes back what the level
/// approved before it: L1 (`curl`, level-approved) waits for a human once the
/// human refuses L2 (`curl`), and a level-approved line that won a race with
/// the block is refused at run time. A `curl` line a human activated still
/// runs.
#[tokio::test]
#[serial_test::serial]
async fn a_block_takes_back_the_levels_earlier_approvals_of_that_binary() {
    let state = state();
    two_projects(&state).await;
    // Under Standard: L2 waits; L3 waits, and a human activates it.
    let l2 = agent_create(
        &state,
        agent_line("pa", "curl", &["https://two.test"]),
        "ra",
    )
    .await;
    let l3 = agent_create(
        &state,
        agent_line("pa", "curl", &["https://three.test"]),
        "ra",
    )
    .await;
    let l3 = activate_line(&state, &l3).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let l1 = agent_create(
        &state,
        agent_line("pa", "curl", &["https://one.test"]),
        "ra",
    )
    .await;
    assert_eq!(l1.approved_by_trust, Some(true), "the level approves L1");
    // A `curl` line of another project keeps its approval.
    set_level(&state, TrustScope::Room, Some("rb"), TrustLevel::Trusted).await;
    let other = agent_create(&state, agent_line("pb", "curl", &["https://b.test"]), "rb").await;
    assert_eq!(other.approved_by_trust, Some(true));

    refuse(&state, &l2).await;

    let l1_now = stored_quick_exec(&state, &l1.id).await;
    assert_eq!(l1_now.approved_by_trust, None, "L1 is taken back");
    assert_eq!(l1_now.unmodelled_args_approved, None);
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&l1_now).is_some());
    let l3_now = stored_quick_exec(&state, &l3.id).await;
    assert_eq!(
        l3_now.unmodelled_args_approved,
        Some(true),
        "a human's line"
    );
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&l3_now).is_none());
    let other_now = stored_quick_exec(&state, &other.id).await;
    assert_eq!(other_now.approved_by_trust, Some(true), "another project");

    // The race: a level's approval written after the block (here by hand) is
    // still refused when the line runs; the human's line runs.
    let id = l1.id.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE quick_execs SET unmodelled_args_approved = 1, approved_by_trust = 1 \
                 WHERE id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let raced = stored_quick_exec(&state, &l1.id).await;
    let (raced_check, human_check) = state
        .db
        .with_conn(move |conn| {
            Ok((
                crate::db::quick_execs::refuse_blocked_level_line(conn, &raced)
                    .map_err(|e| e.to_string()),
                crate::db::quick_execs::refuse_blocked_level_line(conn, &l3_now)
                    .map_err(|e| e.to_string()),
            ))
        })
        .await
        .unwrap();
    let error = raced_check.expect_err("a level's line of a blocked binary does not run");
    assert!(error.contains("curl"), "{error}");
    human_check.expect("a human's line runs");
}

/// KT-2212 (round 10, owner decision of 5 December 2026) — a command is never
/// a wrapper or a launcher, for an agent or a human: `timeout -- 5 curl`,
/// `nice bash -c x`, `ltrace -A 10 curl`, `arch -arm64 curl` and
/// `TIMEOUT.exe x` are refused at save, and so is an Exec allowlist entry
/// `nice`. Every program the wrapper table models is refused, so a wrapper
/// added to it later is too. A plain program is still a command.
#[tokio::test]
#[serial_test::serial]
async fn a_wrapper_or_a_launcher_is_refused_as_a_command_at_save() {
    let state = state();
    two_projects(&state).await;
    for (command, args) in [
        ("timeout", vec!["--", "5", "curl", "https://t.test"]),
        ("nice", vec!["bash", "-c", "x"]),
        ("ltrace", vec!["-A", "10", "curl", "https://l.test"]),
        ("arch", vec!["-arm64", "curl", "https://a.test"]),
        ("TIMEOUT.exe", vec!["x"]),
        ("sandbox-exec", vec!["-n", "no-network", "curl"]),
    ] {
        for by_agent in [true, false] {
            let Json(saved) = crate::api::quick_execs::create_as_in(
                state.clone(),
                agent_line("pa", command, &args),
                by_agent,
                room("ra"),
            )
            .await;
            assert!(saved.data.is_none(), "{command} (agent: {by_agent})");
            let error = saved.error.unwrap_or_default();
            assert!(
                error.contains("cannot invoke a shell or command wrapper"),
                "{command}: {error}"
            );
            assert!(error.contains("timeout field"), "{command}: {error}");
        }
    }
    let plain = agent_create(&state, agent_line("pa", "curl", &["https://a.test"]), "ra").await;
    assert_eq!(plain.command, "curl", "a plain program is a command");

    // Every program the classifier unwraps is refused (derived from its table).
    for wrapper in [
        "env",
        "xargs",
        "sudo",
        "stdbuf",
        "caffeinate",
        "flock",
        "watch",
    ] {
        assert!(
            crate::api::quick_execs::wrapper_command_refusal(wrapper).is_some(),
            "{wrapper}"
        );
    }
    for program in ["curl", "aws", "python3", "g++-13", "make"] {
        assert!(
            crate::api::quick_execs::wrapper_command_refusal(program).is_none(),
            "{program}"
        );
    }

    // The workflow paths: an allowlist entry `nice`, and an Exec step whose
    // command is a wrapper, by a human.
    let mut nice_allowed = exec_workflow(serde_json::json!(["s3", "ls"]));
    nice_allowed.exec_allowlist = vec!["aws".into(), "nice".into()];
    let Json(refused) = create_as(state.clone(), nice_allowed, WorkflowWriter::Human).await;
    let error = refused.error.unwrap_or_default();
    assert!(!refused.success, "an allowlist entry `nice`");
    assert!(error.contains("command wrapper"), "{error}");
    let mut timeout_step = exec_workflow(serde_json::json!(["5", "aws", "s3", "ls"]));
    timeout_step.exec_allowlist = vec!["timeout".into()];
    timeout_step.steps[0].exec_command = Some("timeout".into());
    let Json(refused) = create_as(state.clone(), timeout_step, WorkflowWriter::Human).await;
    assert!(!refused.success, "an Exec step `timeout`");
    let Json(fine) = create_as(
        state.clone(),
        exec_workflow(serde_json::json!(["s3", "ls"])),
        WorkflowWriter::Human,
    )
    .await;
    assert!(fine.success, "{:?}", fine.error);
}

/// KT-2212 (round 11, item 1) — launchers outside the wrapper table are
/// refused at save too, one case per class: a listed name (`xcrun`, `rtk`,
/// `lockf`, `taskpolicy`, `screen`), a program the classifier's own model
/// gives a plain argument the program role (`npx`, `bunx`, `uvx`, `gdb`), and
/// a packaged copy of a wrapper (`gnice`, `genv`, `gstdbuf`, `uu-env`).
/// Common programs, including those whose name starts with `g`, stay commands.
#[tokio::test]
#[serial_test::serial]
async fn launchers_outside_the_wrapper_table_are_refused_at_save() {
    let state = state();
    two_projects(&state).await;
    for (command, args) in [
        ("xcrun", vec!["curl", "https://x.test"]),
        ("rtk", vec!["proxy", "curl", "https://r.test"]),
        ("lockf", vec!["/tmp/l", "curl"]),
        ("taskpolicy", vec!["curl"]),
        ("screen", vec!["-dm", "curl"]),
        ("npx", vec!["-c", "x"]),
        ("bunx", vec!["curl"]),
        ("uvx", vec!["curl"]),
        ("gdb", vec!["curl"]),
        ("gnice", vec!["curl"]),
        ("genv", vec!["curl"]),
        ("gstdbuf", vec!["-o0", "curl"]),
        ("uu-env", vec!["curl"]),
    ] {
        let Json(saved) = crate::api::quick_execs::create_as_in(
            state.clone(),
            agent_line("pa", command, &args),
            false,
            room("ra"),
        )
        .await;
        assert!(saved.data.is_none(), "{command} was saved");
        let error = saved.error.unwrap_or_default();
        assert!(
            error.contains("cannot invoke a shell or command wrapper"),
            "{command}: {error}"
        );
    }
    for program in [
        "curl", "python3", "node", "git", "gh", "gcc", "grep", "gzip", "go", "docker", "npm",
        "pnpm", "cargo", "uv", "make", "jq", "aws", "kubectl", "ssh", "find", "awk", "gawk", "sed",
        "tar", "gtar", "deno", "gfind", "gsed", "date", "echo",
    ] {
        assert!(
            crate::api::quick_execs::wrapper_command_refusal(program).is_none(),
            "{program} is a command"
        );
    }
}

/// KT-2212 round 12 (S1, S5, NIT) — more launchers are refused at save, one
/// case per class: a newly listed name (`apply`, the setarch family, `dtrace`,
/// the malloc tools), a loader family matched by prefix (`ld-linux-*.so.N`,
/// `ld-musl-*`), a GNU or uutils copy of a coreutils wrapper (`gtimeout`,
/// `gxargs`, `uu-env`), and a Windows name with a trailing dot (`env.exe.`).
/// The `g` prefix maps onto wrappers only: `gperf` (GNU's perfect hash
/// generator) is a command.
#[tokio::test]
#[serial_test::serial]
async fn round_12_launchers_are_refused_at_save() {
    let state = state();
    two_projects(&state).await;
    for (command, args) in [
        ("apply", vec!["curl", "https://a.test"]),
        ("setarch", vec!["x86_64", "curl"]),
        ("linux64", vec!["curl"]),
        ("x86_64", vec!["curl"]),
        ("i386", vec!["curl"]),
        ("dtrace", vec!["-c", "curl"]),
        ("heap", vec!["-atExit", "--", "curl"]),
        ("vmmap", vec!["-atExit", "--", "curl"]),
        ("stringdups", vec!["-atExit", "--", "curl"]),
        ("malloc_history", vec!["-atExit", "--", "curl"]),
        ("ld-linux-x86-64.so.2", vec!["/usr/bin/curl"]),
        ("ld-musl-x86_64.so.1", vec!["/usr/bin/curl"]),
        ("gtimeout", vec!["5", "curl"]),
        ("gxargs", vec!["curl"]),
        ("uu-env", vec!["curl"]),
        ("env.exe.", vec!["curl"]),
        ("TIMEOUT.exe.", vec!["5", "curl"]),
        // KT-2212 round 13 (item 9): the loader, setarch, SELinux, GNU
        // parallel, moreutils and init-shim gaps the review named.
        ("ld-2.31.so", vec!["/usr/bin/curl"]),
        ("ld-elf.so.1", vec!["/usr/bin/curl"]),
        ("ld-lsb-x86-64.so.3", vec!["/usr/bin/curl"]),
        ("qemu-x86_64", vec!["/usr/bin/curl"]),
        ("i486", vec!["curl"]),
        ("i586", vec!["curl"]),
        ("runcon", vec!["ctx", "curl"]),
        ("gruncon", vec!["ctx", "curl"]),
        ("uu-runcon", vec!["ctx", "curl"]),
        ("sem", vec!["curl"]),
        ("niceload", vec!["curl"]),
        ("pee", vec!["curl"]),
        ("ifne", vec!["curl"]),
        ("lckdo", vec!["/tmp/lock", "curl"]),
        ("mispipe", vec!["curl x", "cat"]),
        ("tini", vec!["--", "curl"]),
        ("dumb-init", vec!["curl"]),
        ("eatmydata", vec!["curl"]),
        ("trickle", vec!["-d", "10", "curl"]),
        ("grc", vec!["curl"]),
    ] {
        let Json(saved) = crate::api::quick_execs::create_as_in(
            state.clone(),
            agent_line("pa", command, &args),
            false,
            room("ra"),
        )
        .await;
        assert!(saved.data.is_none(), "{command} was saved");
        let error = saved.error.unwrap_or_default();
        assert!(
            error.contains("cannot invoke a shell or command wrapper"),
            "{command}: {error}"
        );
    }
    assert_eq!(crate::models::program_binary("curl.exe."), "curl");
    assert!(crate::models::is_denied_program("bash.exe."));
    for program in [
        "gperf", "gtar", "gawk", "gzip", "gcc", "gmake", "ld", "lddtree",
    ] {
        assert!(
            crate::api::quick_execs::wrapper_command_refusal(program).is_none(),
            "{program} is a command"
        );
    }
}

/// KT-2212 round 12 (S2) — a line whose argument names a program to run
/// (`npm exec curl`, `pnpm dlx`, `uv tool run`, …) is never approved by a
/// trust level: it waits for a human, so the program a level-approved line
/// runs is always its command, the one a block names. The same agent line
/// without the subcommand launcher is the level's.
#[tokio::test]
#[serial_test::serial]
async fn a_line_naming_a_program_in_an_argument_is_never_the_levels() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let control = agent_create(&state, agent_line("pa", "curl", &["https://c.test"]), "ra").await;
    assert_eq!(control.approved_by_trust, Some(true), "the level approves");
    for (command, args) in [
        ("npm", vec!["exec", "curl", "https://x.test"]),
        ("npm", vec!["exec", "-c", "echo hi"]),
        ("pnpm", vec!["dlx", "cowsay", "hi"]),
        ("uv", vec!["tool", "run", "ruff"]),
        ("uv", vec!["run", "curl"]),
        ("pipx", vec!["run", "black"]),
        ("git", vec!["bisect", "run", "curl"]),
        ("find", vec![".", "-exec", "curl", "{}", ";"]),
        // KT-2212 round 13 (item 2): npm's prefixes, pnpm's fallback to exec,
        // the Windows suffixes and `--entrypoint`.
        ("npm", vec!["exe", "curl", "https://x.test"]),
        ("npm", vec!["exe", "-c", "echo"]),
        ("npm.cmd", vec!["exec", "curl"]),
        ("NPM.CMD.", vec!["exe", "curl"]),
        ("pnpm", vec!["curl", "https://x"]),
        ("pnpm.cmd", vec!["dlx", "x"]),
        ("docker", vec!["run", "--entrypoint", "curl", "img"]),
        ("docker", vec!["run", "--entrypoint=curl", "img"]),
        ("podman", vec!["run", "--entrypoint", "curl", "img"]),
        // Round 13 (item 6).
        ("deno", vec!["run", "x"]),
        ("docker", vec!["run", "img", "curl"]),
        ("docker", vec!["exec", "ctr", "curl"]),
        ("podman", vec!["run", "img", "curl"]),
        ("kubectl", vec!["exec", "pod", "--", "curl"]),
    ] {
        let as_strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert!(
            crate::core::argv_roles::runs_an_argument_program(command, &as_strings),
            "{command} {args:?}: the classifier names a program"
        );
        let Json(saved) = crate::api::quick_execs::create_as_in(
            state.clone(),
            agent_line("pa", command, &args),
            true,
            room("ra"),
        )
        .await;
        if let Some(line) = saved.data {
            assert_ne!(
                line.approved_by_trust,
                Some(true),
                "{command} {args:?}: the level approved it"
            );
            assert_ne!(line.unmodelled_args_approved, Some(true), "{command}");
        }
    }
    // Controls (round 13): npm and pnpm's own commands name no program.
    for (command, args) in [
        ("npm", vec!["view", "x"]),
        ("pnpm", vec!["install"]),
        ("npm", vec!["install", "left-pad"]),
    ] {
        let as_strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert!(
            !crate::core::argv_roles::runs_an_argument_program(command, &as_strings),
            "{command} {args:?}: no program in an argument"
        );
        assert!(
            crate::api::quick_execs::wrapper_command_refusal(command).is_none(),
            "{command} stays a command"
        );
    }
    let npm_view = agent_create(&state, agent_line("pa", "npm", &["view", "x"]), "ra").await;
    assert_eq!(
        npm_view.approved_by_trust,
        Some(true),
        "npm view: the level's"
    );
    // The three the review named are saved, waiting.
    for (command, args) in [
        ("npm", vec!["exec", "curl"]),
        ("pnpm", vec!["dlx", "cowsay"]),
        ("uv", vec!["tool", "run", "ruff"]),
    ] {
        let line = agent_create(&state, agent_line("pa", command, &args), "ra").await;
        assert_eq!(line.approved_by_trust, None, "{command}: waits");
        assert!(
            crate::core::inline_code::saved_quick_exec_waiting(&line).is_some(),
            "{command}: waits for a human"
        );
    }
}

/// KT-2212 round 12 (S2) — a line a level approved before the rule, whose
/// argument names a program (`npm exec curl`), is held at run through `/run`:
/// nothing starts, and the level's approval is withdrawn and journalled. A
/// human's activation of the same line runs.
#[tokio::test]
#[serial_test::serial]
async fn a_level_approved_argument_program_line_is_held_at_run() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let line = legacy_level_line(&state, "legacy-npm", "npm", &["exec", "curl"]).await;
    let run = run_saved(&state, &line.id).await;
    assert!(!run.success);
    assert_eq!(run.exit_code, None, "nothing started");
    let error = run.error.unwrap_or_default();
    assert!(error.contains("names a program"), "{error}");
    let after = stored_quick_exec(&state, &line.id).await;
    assert_eq!(after.approved_by_trust, None);
    assert_eq!(after.unmodelled_args_approved, None);
    assert!(
        withdrawn_logged(&state)
            .await
            .iter()
            .any(|entry| entry.object_id.as_deref() == Some("legacy-npm")),
        "the withdrawal is journalled"
    );
}

/// Store `line` as it is, past every save rule: a row written before round 10
/// (a wrapper command, a non-ASCII name), approved by a level.
async fn legacy_level_line(state: &AppState, id: &str, command: &str, args: &[&str]) -> QuickExec {
    let line = QuickExec {
        id: id.to_owned(),
        name: format!("legacy {id}"),
        icon: String::new(),
        description: String::new(),
        project_id: Some("pa".into()),
        command: command.to_owned(),
        args: args.iter().map(|s| s.to_string()).collect(),
        timeout_secs: 30,
        output_format: CollectQuickExecOutputFormat::default(),
        variables: Vec::new(),
        pinned: false,
        unmodelled_args_approved: Some(true),
        agent_written: Some(true),
        approved_by_trust: Some(true),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    let stored = line.clone();
    state
        .db
        .with_conn(move |conn| {
            crate::db::quick_execs::insert_quick_exec(conn, &stored)?;
            // Journal the level's grant, as a level approval leaves it.
            crate::db::trust::grant(
                conn,
                &room("ra"),
                TrustApproval::QuickExecLine,
                &format!("Quick Exec « {} »", stored.name),
                Some("pa"),
                Some(crate::db::trust::TrustObject::quick_exec(&stored.id)),
            )?;
            Ok(())
        })
        .await
        .unwrap();
    line
}

/// KT-2212 (round 10, item 2) — a line stored before the rule with a command
/// the save rules now refuse (`awſ`, `nice curl`), approved by the level, is
/// refused at run naming why and the way out, nothing starts, and the level's
/// approval is withdrawn and journalled; it shows as needing a human in the
/// pending list. A human's activation does not unblock it.
#[tokio::test]
#[serial_test::serial]
async fn a_stored_line_the_save_rules_now_refuse_is_refused_at_run() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    for (id, command, args) in [
        ("legacy-folded", "aw\u{17f}", vec!["s3", "ls"]),
        ("legacy-nice", "nice", vec!["curl", "https://n.test"]),
    ] {
        let line = legacy_level_line(&state, id, command, &args).await;
        let run = run_saved(&state, &line.id).await;
        assert!(!run.success, "{id}");
        assert_eq!(run.exit_code, None, "{id}: nothing started");
        let error = run.error.unwrap_or_default();
        assert!(error.contains("is no longer accepted"), "{id}: {error}");
        assert!(error.contains("edit the line"), "{id}: {error}");
        let after = stored_quick_exec(&state, &line.id).await;
        assert_eq!(
            after.approved_by_trust, None,
            "{id}: the level's mark is gone"
        );
        assert_eq!(after.unmodelled_args_approved, None, "{id}");
        assert!(
            withdrawn_logged(&state)
                .await
                .iter()
                .any(|entry| entry.object_id.as_deref() == Some(id)),
            "{id}: the withdrawal is journalled"
        );
        let Json(pending) =
            crate::api::quick_execs::pending_approvals(axum::extract::State(state.clone())).await;
        let card = pending
            .data
            .unwrap_or_default()
            .into_iter()
            .find(|item| item.id == id)
            .unwrap_or_else(|| panic!("{id}: listed as needing a human"));
        assert!(
            card.message.contains("is no longer accepted"),
            "{}",
            card.message
        );
        // Round 11: flagged as stale, with nothing to refuse.
        assert_eq!(card.stale, Some(true), "{id}");
        assert_eq!(card.refusal_blocks, None, "{id}");
    }
    // A human's activation (made outside the save rules) still runs nothing.
    let legacy = legacy_level_line(&state, "legacy-human", "timeout", &["5", "curl"]).await;
    let id = legacy.id.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE quick_execs SET approved_by_trust = 0, unmodelled_args_approved = 1 \
                 WHERE id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let run = run_saved(&state, &legacy.id).await;
    assert!(!run.success);
    assert!(run
        .error
        .unwrap_or_default()
        .contains("no activation unblocks it"));
}

/// KT-2212 (round 11, item 2) — a stale line is not an activation to give:
/// `/activate`, `/refuse-activation` and `activate-batch` refuse it with the
/// stale message and change nothing, for an agent's line and a human's
/// (`timeout 30 curl` saved before round 10). A batch listing a stale line
/// activates nothing, and the same batch without it activates the rest.
#[tokio::test]
#[serial_test::serial]
async fn a_stale_line_can_be_neither_activated_nor_refused() {
    let state = state();
    two_projects(&state).await;
    let agent_stale = legacy_level_line(&state, "stale-agent", "nice", &["curl", "x"]).await;
    let human_stale = legacy_level_line(&state, "stale-human", "timeout", &["30", "curl"]).await;
    let human_id = human_stale.id.clone();
    let agent_id = agent_stale.id.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE quick_execs SET agent_written = 0, approved_by_trust = 0, \
                 unmodelled_args_approved = 0 WHERE id = ?1",
                [&human_id],
            )?;
            conn.execute(
                "UPDATE quick_execs SET approved_by_trust = 0, unmodelled_args_approved = 0 \
                 WHERE id = ?1",
                [&agent_id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    for stale in [&agent_stale, &human_stale] {
        let item = stored_quick_exec(&state, &stale.id).await;
        let Json(activated) = crate::api::quick_execs::activate(
            axum::extract::State(state.clone()),
            axum::extract::Path(item.id.clone()),
            None,
            None,
            Json(activation_of(&item)),
        )
        .await;
        let error = activated.error.unwrap_or_default();
        assert!(activated.data.is_none(), "{}: activated", item.id);
        assert!(error.contains("is no longer accepted"), "{error}");
        let Json(refused) = crate::api::quick_execs::refuse_activation(
            axum::extract::State(state.clone()),
            axum::extract::Path(item.id.clone()),
            None,
            None,
            Json(activation_of(&item)),
        )
        .await;
        assert!(!refused.success, "{}: refused", item.id);
        let after = stored_quick_exec(&state, &item.id).await;
        assert_ne!(after.unmodelled_args_approved, Some(true), "{}", item.id);
    }
    let blocks = state
        .db
        .with_read_conn(|conn| crate::db::quick_execs::list_binary_blocks(conn, Some("pa")))
        .await
        .unwrap();
    assert!(
        blocks.is_empty(),
        "a stale line's refusal blocks no wrapper"
    );

    // The batch: a stale line refuses the whole list, naming it.
    let waiting = agent_create(&state, agent_line("pa", "curl", &["https://b.test"]), "ra").await;
    let batch = |items: Vec<QuickExec>| crate::api::quick_execs::ActivateQuickExecBatchRequest {
        lines: items
            .iter()
            .map(|item| crate::api::quick_execs::ActivateQuickExecBatchLine {
                id: item.id.clone(),
                execution: activation_of(item),
            })
            .collect(),
    };
    let human_now = stored_quick_exec(&state, &human_stale.id).await;
    let Json(all) = crate::api::quick_execs::activate_batch(
        axum::extract::State(state.clone()),
        None,
        None,
        Json(batch(vec![waiting.clone(), human_now])),
    )
    .await;
    assert!(all.data.is_none(), "all or nothing");
    assert_eq!(
        stored_quick_exec(&state, &waiting.id)
            .await
            .unmodelled_args_approved,
        None,
        "nothing was activated"
    );
    let Json(rest) = crate::api::quick_execs::activate_batch(
        axum::extract::State(state.clone()),
        None,
        None,
        Json(batch(vec![waiting.clone()])),
    )
    .await;
    assert!(rest.data.is_some(), "{:?}", rest.error);
}

/// A CollectApiData step with one source: saved Quick Exec `id`, or an inline
/// `command` line, run in project `pa` through the step executor.
async fn collect_in_pa(state: &AppState, step: &WorkflowStep, allowlist: &[&str]) -> String {
    let allowlist: Vec<String> = allowlist.iter().map(|s| s.to_string()).collect();
    crate::workflows::collect_api_data_step::execute_collect_api_data_step(
        step,
        Some("pa"),
        state,
        &crate::workflows::template::TemplateContext::new(),
        crate::workflows::api_call_executor::ApiCallLogContext::manual_test(),
        &allowlist,
        &std::env::temp_dir().to_string_lossy(),
        &crate::core::api_access::ApiCaller::Human,
    )
    .await
    .result
    .output
}

fn collect_step(source: CollectApiDataSource) -> WorkflowStep {
    WorkflowStep {
        name: "collect".into(),
        step_type: StepType::CollectApiData,
        collect_api_data: Some(CollectApiDataConfig {
            sources: vec![source],
            concurrent_limit: None,
        }),
        ..WorkflowStep::default()
    }
}

fn saved_source(id: &str) -> CollectApiDataSource {
    serde_json::from_value(serde_json::json!({"alias": "x", "quick_exec_id": id})).unwrap()
}

/// KT-2212 (round 10, item 6) — the run-time block recheck of a line only a
/// level approved, driven through `/run` and through a CollectApiData run: a
/// level's approval written after the block (the race) is refused by name on
/// both, before anything starts; the line a human activated runs past it.
#[tokio::test]
#[serial_test::serial]
async fn the_run_time_block_recheck_holds_on_run_and_on_collect_api_data() {
    let state = state();
    two_projects(&state).await;
    let marker = tempfile::tempdir().unwrap();
    let touched = marker.path().join("raced");
    let refused = agent_create(&state, agent_line("pa", "touch", &["/nowhere/x"]), "ra").await;
    refuse(&state, &refused).await;
    // The race: a level's approval of a `touch` line lands after the block.
    let raced = agent_create(
        &state,
        agent_line("pa", "touch", &[touched.to_str().unwrap()]),
        "ra",
    )
    .await;
    let id = raced.id.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE quick_execs SET unmodelled_args_approved = 1, approved_by_trust = 1 \
                 WHERE id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let run = run_saved(&state, &raced.id).await;
    let error = run.error.unwrap_or_default();
    assert!(error.contains("blocked `touch`"), "/run: {error}");
    let collected = collect_in_pa(&state, &collect_step(saved_source(&raced.id)), &["touch"]).await;
    assert!(
        collected.contains("blocked `touch`"),
        "CollectApiData: {collected}"
    );
    assert!(!touched.exists(), "nothing ran");
}

/// The workflow of an agent in `pa` (or no project) with `step`, approved by
/// the level of room `ra` at Trusted.
async fn agent_workflow_in(
    state: &AppState,
    project: Option<&str>,
    allowlist: &[&str],
    step: serde_json::Value,
) -> Workflow {
    let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
        "name": format!("wf {}", uuid::Uuid::new_v4()), "project_id": project,
        "trigger": {"type": "Manual"}, "exec_allowlist": allowlist, "steps": [step]
    }))
    .unwrap();
    let Json(created) = create_as(state.clone(), request, WorkflowWriter::Agent).await;
    assert!(created.success, "{:?}", created.error);
    let origin = if project == Some("pb") { "rb" } else { "ra" };
    approve_exec_steps_by_trust(state, created, &room(origin))
        .await
        .data
        .expect("the workflow")
}

async fn stored_workflow(state: &AppState, id: &str) -> Workflow {
    let id = id.to_owned();
    state
        .db
        .with_conn(move |conn| crate::db::workflows::get_workflow(conn, &id))
        .await
        .unwrap()
        .expect("stored")
}

/// KT-2212 (round 10, items 3 and 4) — a block takes back the level's
/// approval of an agent's Exec step running that binary, and of a step whose
/// inline CollectApiData source does; a step that won a race with the block is
/// refused at run; the level approves no step of a project-less workflow, nor
/// one whose setup command or inline source runs a blocked binary.
#[tokio::test]
#[serial_test::serial]
async fn a_block_holds_exec_steps_setup_commands_and_inline_sources() {
    let state = state();
    two_projects(&state).await;
    // The line the human refuses later, saved while it waits (Standard).
    let refused = agent_create(&state, agent_line("pa", "aws", &["s3", "ls"]), "ra").await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let exec_step = serde_json::json!({
        "name": "list", "step_type": {"type": "Exec"}, "exec_command": "aws",
        "exec_args": ["s3", "ls", "{{x}}"]
    });
    let source_step = serde_json::json!({
        "name": "collect", "step_type": {"type": "CollectApiData"},
        "collect_api_data": {"sources": [{"alias": "s", "quick_exec": {
            "command": "aws", "args": ["s3", "ls", "{{x}}"]
        }}]}
    });
    let exec_wf = agent_workflow_in(&state, Some("pa"), &["aws"], exec_step.clone()).await;
    assert_eq!(
        exec_wf.steps[0].exec_approved_by_trust,
        Some(true),
        "approved"
    );
    let source_wf = agent_workflow_in(&state, Some("pa"), &["aws"], source_step.clone()).await;
    assert_eq!(
        source_wf.steps[0].exec_approved_by_trust,
        Some(true),
        "the inline source's step is approved"
    );
    // Item 4: a project-less workflow's steps are never the level's.
    let global = agent_workflow_in(&state, None, &["aws"], exec_step.clone()).await;
    assert_eq!(global.steps[0].exec_approved_by_trust, None, "no project");

    // The human refuses an `aws` line in `pa`: both steps are taken back.
    refuse(&state, &refused).await;
    for (what, workflow) in [("Exec", &exec_wf), ("inline source", &source_wf)] {
        let now = stored_workflow(&state, &workflow.id).await;
        assert_eq!(now.steps[0].exec_approved_by_trust, None, "{what}");
        assert_eq!(now.steps[0].exec_unmodelled_args_approved, None, "{what}");
    }

    // Item 4: a setup command, or an inline source, running a blocked binary
    // is not approved by the level.
    let setup_step = serde_json::json!({
        "name": "list", "step_type": {"type": "Exec"}, "exec_command": "gcloud",
        "exec_args": ["{{x}}"], "exec_setup_command": "aws", "exec_setup_args": ["s3", "ls"]
    });
    let setup_wf = agent_workflow_in(&state, Some("pa"), &["gcloud", "aws"], setup_step).await;
    assert_eq!(setup_wf.steps[0].exec_approved_by_trust, None, "setup aws");
    let held_source = agent_workflow_in(&state, Some("pa"), &["aws"], source_step).await;
    assert_eq!(
        held_source.steps[0].exec_approved_by_trust, None,
        "source aws"
    );
    let other = agent_workflow_in(&state, Some("pb"), &["aws"], exec_step).await;
    assert_eq!(other.steps[0].exec_approved_by_trust, Some(true), "pb");

    // The race: a level's approval written after the block is refused at run,
    // for the Exec step and for the inline source.
    let mut raced = exec_wf.steps[0].clone();
    raced.exec_unmodelled_args_approved = Some(true);
    raced.exec_approved_by_trust = Some(true);
    let outcome = crate::workflows::exec_step::execute_workflow_exec_step(
        &state.db,
        "wf-raced",
        &raced,
        &["aws".to_string()],
        &std::env::temp_dir().to_string_lossy(),
        &crate::workflows::template::TemplateContext::new(),
        Some("pa"),
        None,
        1024,
    )
    .await;
    assert!(
        outcome.result.output.contains("blocked `aws`")
            || format!("{:?}", outcome.result).contains("blocked `aws`"),
        "{:?}",
        outcome.result
    );
    let mut raced_source = source_wf.steps[0].clone();
    raced_source.exec_unmodelled_args_approved = Some(true);
    raced_source.exec_approved_by_trust = Some(true);
    let collected = collect_in_pa(&state, &raced_source, &["aws"]).await;
    assert!(collected.contains("a human blocked `aws`"), "{collected}");
}

/// KT-2212 (round 10, item 6) — the blocked-commands list is a human's: a
/// request the MCP bridge marked as an agent's is refused.
#[tokio::test]
#[serial_test::serial]
async fn the_blocked_commands_list_refuses_an_agent() {
    let state = state();
    two_projects(&state).await;
    let marker = Some(axum::Extension(crate::core::bridge_token::AgentMarker {
        discussion_id: Some("ra".into()),
    }));
    let (status, Json(agent)) = crate::api::trust::quick_exec_blocks(
        axum::extract::State(state.clone()),
        None,
        marker,
        axum::extract::Query(crate::api::trust::QuickExecBlocksQuery { project_id: None }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(agent.data.is_none());
    let (status, Json(human)) = crate::api::trust::quick_exec_blocks(
        axum::extract::State(state.clone()),
        None,
        None,
        axum::extract::Query(crate::api::trust::QuickExecBlocksQuery { project_id: None }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", human.error);
}

/// An Exec step `name` running `command args`, approved by a level.
fn level_exec_step(name: &str, command: &str, args: &[&str]) -> WorkflowStep {
    WorkflowStep {
        name: name.into(),
        step_type: StepType::Exec,
        exec_command: Some(command.into()),
        exec_args: args.iter().map(|s| s.to_string()).collect(),
        exec_unmodelled_args_approved: Some(true),
        exec_agent_written: Some(true),
        exec_approved_by_trust: Some(true),
        ..WorkflowStep::default()
    }
}

/// Store `steps` and `on_failure` as a workflow of project `pa`, past every
/// save rule (a level's approval that won a race, or a row stored before a
/// rule), and run it through the real runner. Project `pa` gets a real
/// directory so the run has a working directory.
async fn run_raw_workflow_in_pa(
    state: &AppState,
    steps: Vec<WorkflowStep>,
    on_failure: Vec<WorkflowStep>,
    dir: &std::path::Path,
) -> (Workflow, WorkflowRun) {
    let id = uuid::Uuid::new_v4().to_string();
    run_raw_workflow_in_pa_as(state, &id, steps, on_failure, dir).await
}

/// [`run_raw_workflow_in_pa`] with the workflow id the caller chose (a level's
/// grant can then be journalled on its stored steps before the run).
async fn run_raw_workflow_in_pa_as(
    state: &AppState,
    id: &str,
    steps: Vec<WorkflowStep>,
    on_failure: Vec<WorkflowStep>,
    dir: &std::path::Path,
) -> (Workflow, WorkflowRun) {
    let template: Workflow = serde_json::from_value(serde_json::json!({
        "id": id, "name": format!("raw {}", uuid::Uuid::new_v4()),
        "project_id": "pa", "trigger": {"type": "Manual"}, "steps": [], "enabled": false,
        "actions": [], "safety": {}, "workspace_config": null, "concurrency_limit": null,
        "exec_allowlist": [],
        "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now()
    }))
    .unwrap();
    let mut workflow = template;
    workflow.exec_allowlist = vec!["touch".into(), "nice".into(), "timeout".into()];
    workflow.steps = steps;
    workflow.on_failure = on_failure;
    let mut run: WorkflowRun = serde_json::from_value(serde_json::json!({
        "id": uuid::Uuid::new_v4().to_string(), "workflow_id": workflow.id,
        "status": "Pending", "step_results": [], "tokens_used": 0,
        "started_at": chrono::Utc::now()
    }))
    .unwrap();
    let (stored, saved, path) = (
        workflow.clone(),
        run.clone(),
        dir.to_string_lossy().to_string(),
    );
    state
        .db
        .with_conn(move |conn| {
            conn.execute("UPDATE projects SET path = ?1 WHERE id = 'pa'", [&path])?;
            crate::db::workflows::insert_workflow(conn, &stored)?;
            crate::db::workflows::insert_run(conn, &saved)?;
            Ok(())
        })
        .await
        .unwrap();
    let config = crate::core::config::default_config();
    crate::workflows::runner::execute_run(
        state.clone(),
        &workflow,
        &mut run,
        &config.tokens,
        &config.agents,
        None,
        None,
        None,
    )
    .await
    .unwrap();
    (workflow, run)
}

fn step_output(run: &WorkflowRun, name: &str) -> String {
    run.step_results
        .iter()
        .filter(|result| result.step_name == name)
        .map(|result| result.output.clone())
        .collect::<Vec<_>>()
        .join("\n")
}

/// KT-2212 (round 11, item 4) — the runner itself rechecks the block of a
/// level-approved Exec step, on the main path and in `on_failure`: a step
/// whose level approval won a race with a human's `touch` block is refused by
/// name before it starts, and so is the rollback step. Reverting either runner
/// call to `execute_exec_step_for_project` fails this test.
#[tokio::test]
#[serial_test::serial]
async fn the_runner_rechecks_the_block_on_the_main_path_and_in_on_failure() {
    let state = state();
    two_projects(&state).await;
    let refused = agent_create(&state, agent_line("pa", "touch", &["/nowhere/x"]), "ra").await;
    refuse(&state, &refused).await;
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main");
    let undo = dir.path().join("undo");
    let (_, run) = run_raw_workflow_in_pa(
        &state,
        vec![level_exec_step("list", "touch", &[main.to_str().unwrap()])],
        vec![level_exec_step("undo", "touch", &[undo.to_str().unwrap()])],
        dir.path(),
    )
    .await;
    for name in ["list", "undo"] {
        let output = step_output(&run, name);
        assert!(output.contains("blocked `touch`"), "{name}: {output}");
    }
    assert!(!main.exists() && !undo.exists(), "nothing ran");
}

/// KT-2212 (round 11, item 3) — a level-approved Exec step whose stored
/// command, setup command or inline source no longer passes the save rules
/// (`nice`, `timeout`) is refused at run by the runner, nothing starts, the
/// level's approval is withdrawn and journalled, and readiness lists it as a
/// stale command to edit, never as an approval to give.
#[tokio::test]
#[serial_test::serial]
async fn a_stale_level_approved_step_loses_its_approval_at_run() {
    let state = state();
    two_projects(&state).await;
    // The level whose grants are journalled below.
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let dir = tempfile::tempdir().unwrap();
    // Each stale line carries a run value, so that, once its level approval
    // is gone, the classifier would also ask a human for it: readiness must
    // still list it as stale only (round 12, S3/S4).
    let stale_steps = || {
        let mut setup = level_exec_step("setup", "touch", &["/nowhere/y"]);
        setup.exec_setup_command = Some("timeout".into());
        setup.exec_setup_args = vec!["5".into(), "touch".into(), "{{x}}".into()];
        let inline = WorkflowStep {
            exec_unmodelled_args_approved: Some(true),
            exec_agent_written: Some(true),
            exec_approved_by_trust: Some(true),
            ..collect_step(
                serde_json::from_value(serde_json::json!({"alias": "s", "quick_exec": {
                    "command": "nice", "args": ["touch", "{{x}}"]
                }}))
                .unwrap(),
            )
        };
        vec![
            level_exec_step("main", "nice", &["touch", "{{x}}"]),
            setup,
            inline,
        ]
    };
    // A human's main step that fails, so the rollback runs.
    let failing = WorkflowStep {
        exec_approved_by_trust: None,
        exec_agent_written: None,
        ..level_exec_step("fail", "touch", &["/nowhere/q"])
    };
    for in_rollback in [false, true] {
        for step in stale_steps() {
            let name = format!("{} (rollback: {in_rollback})", step.name);
            assert!(
                crate::workflows::exec_step::stale_step_refusal(&step).is_some(),
                "{name}: stale"
            );
            // The level's grant, journalled on the very step the run stores.
            let workflow_id = uuid::Uuid::new_v4().to_string();
            let (journal_id, step_name) = (workflow_id.clone(), step.name.clone());
            state
                .db
                .with_conn(move |conn| {
                    let granted = crate::db::trust::grant(
                        conn,
                        &room("ra"),
                        TrustApproval::ExecStepLine,
                        "step",
                        Some("pa"),
                        Some(crate::db::trust::TrustObject::workflow_step(
                            &journal_id,
                            &step_name,
                        )),
                    )?;
                    assert!(granted.is_some(), "the fixture grant is journalled");
                    Ok(())
                })
                .await
                .unwrap();
            let (steps, on_failure) = if in_rollback {
                (vec![failing.clone()], vec![step.clone()])
            } else {
                (vec![step.clone()], Vec::new())
            };
            let (stored, run) =
                run_raw_workflow_in_pa_as(&state, &workflow_id, steps, on_failure, dir.path())
                    .await;
            let output = step_output(&run, &step.name);
            assert!(
                output.contains("refus") && output.contains("timeout"),
                "{name}: {output}"
            );
            let after = stored_workflow(&state, &stored.id).await;
            let kept = if in_rollback {
                &after.on_failure[0]
            } else {
                &after.steps[0]
            };
            assert_eq!(kept.exec_approved_by_trust, None, "{name}");
            assert_eq!(kept.exec_unmodelled_args_approved, None, "{name}");
            // The runner's own hold journalled the withdrawal of THIS grant.
            let journalled = withdrawn_logged(&state)
                .await
                .into_iter()
                .filter(|entry| {
                    entry.object_kind.as_deref()
                        == Some(crate::db::trust::TrustObject::WORKFLOW_STEP)
                        && entry.object_id.as_deref() == Some(workflow_id.as_str())
                        && entry.object_ref.as_deref() == Some(step.name.as_str())
                })
                .count();
            assert_eq!(journalled, 1, "{name}: the runner journals the withdrawal");
            // Readiness: stale, with its reason, and never an approval.
            let readiness = crate::workflows::readiness::assess(&after, &Default::default());
            let of_step: Vec<_> = readiness
                .blockers
                .iter()
                .filter(|blocker| blocker.step.as_deref() == Some(step.name.as_str()))
                .collect();
            // Exactly one per stale phase (round 13, item 7): each of these
            // steps has one stale phase, flagged once (the dedupe with the
            // static refusals of the same phase holds).
            assert_eq!(
                of_step
                    .iter()
                    .filter(|blocker| {
                        blocker.kind == WorkflowBlockerKind::ValidationError
                            && blocker.reason.as_deref()
                                == Some(crate::workflows::readiness::STALE_COMMAND_REASON)
                    })
                    .count(),
                1,
                "{name}: {of_step:?}"
            );
            assert_eq!(
                of_step
                    .iter()
                    .filter(|blocker| blocker.kind == WorkflowBlockerKind::ValidationError)
                    .count(),
                1,
                "{name}: one validation error for its one stale phase: {of_step:?}"
            );
            assert!(
                !of_step
                    .iter()
                    .any(|blocker| blocker.kind == WorkflowBlockerKind::HumanApproval),
                "{name}: a stale line is never an approval to give: {of_step:?}"
            );
        }
    }
}

/// KT-2212 round 12 (S3) — readiness names every stale inline source of a
/// step, not only the first.
#[test]
fn readiness_names_every_stale_inline_source() {
    let mut step = collect_step(
        serde_json::from_value(serde_json::json!({"alias": "a", "quick_exec": {
            "command": "nice", "args": ["curl", "https://x"]
        }}))
        .unwrap(),
    );
    let second: CollectApiDataSource =
        serde_json::from_value(serde_json::json!({"alias": "b", "quick_exec": {
            "command": "timeout", "args": ["5", "curl", "https://y"]
        }}))
        .unwrap();
    step.collect_api_data
        .as_mut()
        .expect("a collect step")
        .sources
        .push(second);
    let stale = crate::workflows::exec_step::stale_phases(&step);
    let aliases: Vec<_> = stale
        .iter()
        .map(|phase| phase.source_alias.as_deref())
        .collect();
    assert_eq!(aliases, vec![Some("a"), Some("b")]);
    let refusal = crate::workflows::exec_step::stale_step_refusal(&step).unwrap();
    assert!(
        refusal.contains("`a`") && refusal.contains("`b`"),
        "{refusal}"
    );
    // Round 13 (item 7): through `assess`, exactly one stale blocker per
    // stale source, and no approval for either.
    let workflow = raw_workflow(vec![step], Vec::new());
    let readiness = crate::workflows::readiness::assess(&workflow, &Default::default());
    let stale: Vec<_> = readiness
        .blockers
        .iter()
        .filter(|blocker| {
            blocker.reason.as_deref() == Some(crate::workflows::readiness::STALE_COMMAND_REASON)
        })
        .collect();
    assert_eq!(stale.len(), 2, "{:?}", readiness.blockers);
    assert!(stale.iter().any(|blocker| blocker.message.contains("`a`")));
    assert!(stale.iter().any(|blocker| blocker.message.contains("`b`")));
    assert!(
        stale
            .iter()
            .all(|blocker| blocker.phase.as_deref() == Some("source")),
        "{stale:?}"
    );
    assert!(
        !readiness
            .blockers
            .iter()
            .any(|blocker| blocker.kind == WorkflowBlockerKind::HumanApproval),
        "{:?}",
        readiness.blockers
    );
}

/// A workflow of project `pa` holding `steps` and `on_failure`, as stored,
/// for the read-only checks (`readiness::assess`, `unsafe_steps_of`).
fn raw_workflow(steps: Vec<WorkflowStep>, on_failure: Vec<WorkflowStep>) -> Workflow {
    let mut workflow: Workflow = serde_json::from_value(serde_json::json!({
        "id": uuid::Uuid::new_v4().to_string(), "name": "raw",
        "project_id": "pa", "trigger": {"type": "Manual"}, "steps": [], "enabled": false,
        "actions": [], "safety": {}, "workspace_config": null, "concurrency_limit": null,
        "exec_allowlist": ["touch", "npm", "docker"],
        "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now()
    }))
    .unwrap();
    workflow.steps = steps;
    workflow.on_failure = on_failure;
    workflow
}

/// KT-2212 (round 8 review, item 5) — the level's approval of an agent's
/// workflow Exec step holds the blocks of the workflow's project: after an
/// `aws` block in `pa`, an agent's Exec step running `aws` in a workflow of
/// `pa` waits; the same step in a workflow of `pb` is the level's.
#[tokio::test]
#[serial_test::serial]
async fn an_exec_step_of_a_blocked_binary_is_not_approved_by_the_level() {
    let state = state();
    two_projects(&state).await;
    let refused = agent_create(&state, agent_line("pa", "aws", &["s3", "ls"]), "ra").await;
    refuse(&state, &refused).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let workflow_of = |project: &str| -> CreateWorkflowRequest {
        let mut request = exec_workflow(serde_json::json!(["s3", "ls", "{{x}}"]));
        request.project_id = Some(project.to_owned());
        request
    };
    let Json(created) = create_as(state.clone(), workflow_of("pa"), WorkflowWriter::Agent).await;
    let held = approve_exec_steps_by_trust(&state, created, &room("ra")).await;
    let step = &held.data.unwrap().steps[0];
    assert_eq!(step.exec_unmodelled_args_approved, None, "blocked in pa");
    assert_eq!(step.exec_approved_by_trust, None);
    assert!(crate::core::inline_code::runtime_refusal(step).is_some());

    let Json(created) = create_as(state.clone(), workflow_of("pb"), WorkflowWriter::Agent).await;
    let granted = approve_exec_steps_by_trust(&state, created, &room("rb")).await;
    let step = &granted.data.unwrap().steps[0];
    assert_eq!(step.exec_approved_by_trust, Some(true), "not blocked in pb");
}

/// KT-2212 round 12 (S2) — an agent's Exec step whose arguments name a
/// program (`npm exec curl {{x}}`) is never approved by the level, in a
/// workflow of a Trusted project; the step that runs `npm` directly is.
#[tokio::test]
#[serial_test::serial]
async fn an_exec_step_naming_a_program_in_an_argument_is_not_the_levels() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let workflow_of = |args: serde_json::Value| -> CreateWorkflowRequest {
        let mut request = exec_workflow(args);
        request.project_id = Some("pa".to_owned());
        request.exec_allowlist = vec!["npm".into()];
        request.steps[0].exec_command = Some("npm".into());
        request
    };
    let Json(created) = create_as(
        state.clone(),
        workflow_of(serde_json::json!(["exec", "curl", "{{x}}"])),
        WorkflowWriter::Agent,
    )
    .await;
    assert!(created.success, "{:?}", created.error);
    let held = approve_exec_steps_by_trust(&state, created, &room("ra")).await;
    let step = held
        .data
        .map(|workflow| workflow.steps[0].clone())
        .unwrap_or_default();
    assert_ne!(step.exec_approved_by_trust, Some(true), "npm exec: waits");
    assert!(crate::workflows::exec_step::step_runs_an_argument_program(
        &WorkflowStep {
            step_type: StepType::Exec,
            exec_command: Some("npm".into()),
            exec_args: vec!["exec".into(), "curl".into(), "{{x}}".into()],
            ..WorkflowStep::default()
        }
    ));

    let Json(created) = create_as(
        state.clone(),
        workflow_of(serde_json::json!(["view", "{{x}}"])),
        WorkflowWriter::Agent,
    )
    .await;
    assert!(created.success, "{:?}", created.error);
    let granted = approve_exec_steps_by_trust(&state, created, &room("ra")).await;
    let step = &granted.data.unwrap().steps[0];
    assert_eq!(
        step.exec_approved_by_trust,
        Some(true),
        "npm view: the level's"
    );
}

/// KT-2212 (round 8 review, item 6) — with an authenticator enrolled, a lift
/// sent without a code is answered `strong_confirmation_required` and leaves
/// no line in the journal: asking for the code is no failed attempt.
#[tokio::test]
#[serial_test::serial]
async fn a_lift_without_a_code_asks_for_it_and_counts_no_failure() {
    use crate::models::LiftQuickExecBinaryBlockRequest;
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    two_projects(&state).await;
    let refused = agent_create(&state, agent_line("pa", "curl", &["https://a.test"]), "ra").await;
    refuse(&state, &refused).await;
    let rows = |state: AppState| async move {
        state
            .db
            .with_conn(|conn| {
                Ok(
                    conn.query_row("SELECT COUNT(*) FROM trust_audit_log", [], |row| {
                        row.get::<_, i64>(0)
                    })?,
                )
            })
            .await
            .unwrap()
    };
    let before = rows(state.clone()).await;
    let (status, Json(asked)) = crate::api::trust::lift_quick_exec_block(
        axum::extract::State(state.clone()),
        Confirm::on(Channel::Ui),
        Json(LiftQuickExecBinaryBlockRequest {
            project_id: "pa".into(),
            binary: "curl".into(),
            confirmed: true,
            proof: Some("  ".into()),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(
        asked.error_code.as_deref(),
        Some("strong_confirmation_required"),
        "{:?}",
        asked.error
    );
    assert_eq!(
        rows(state.clone()).await,
        before,
        "no refused proof journalled"
    );
}

/// KT-2332 — a block lifted already, from another tab, is refused with its own
/// code, which the interface words: never the generic `not_found`.
#[tokio::test]
#[serial_test::serial]
async fn a_block_lifted_twice_is_refused_with_its_own_code() {
    use crate::models::LiftQuickExecBinaryBlockRequest;
    let (state, _dir) = unenrolled();
    two_projects(&state).await;
    let refused = agent_create(&state, agent_line("pa", "curl", &["https://a.test"]), "ra").await;
    refuse(&state, &refused).await;
    let lift = || {
        crate::api::trust::lift_quick_exec_block(
            axum::extract::State(state.clone()),
            Confirm::on(Channel::Ui),
            Json(LiftQuickExecBinaryBlockRequest {
                project_id: "pa".into(),
                binary: "curl".into(),
                confirmed: true,
                proof: None,
            }),
        )
    };
    let (status, Json(first)) = lift().await;
    assert_eq!(status, StatusCode::OK, "{:?}", first.error);
    let (status, Json(again)) = lift().await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{:?}", again.error);
    assert_eq!(
        again.error_code.as_deref(),
        Some("quick_exec_block_already_lifted")
    );
}

// ─── KT-2212 round 13 ───────────────────────────────────────────────────────

/// Round 13 (item 1) — a container or VM runtime client's daemon runs outside
/// the vault sandbox (a bind mount reads any host path): a level in a Trusted
/// room never approves an agent's line driving one, static or not; it waits
/// for a human. A human's activation of the same line still works.
#[tokio::test]
#[serial_test::serial]
async fn a_runtime_client_line_is_never_the_levels() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let control = agent_create(&state, agent_line("pa", "curl", &["https://c.test"]), "ra").await;
    assert_eq!(control.approved_by_trust, Some(true), "the level approves");
    for (command, args) in [
        ("docker", vec!["run", "-d", "-v", "a:/b", "nginx"]),
        ("docker", vec!["cp", "a:/b", "-"]),
        ("docker", vec!["compose", "up"]),
        ("podman", vec!["run", "img"]),
        ("nerdctl", vec!["run", "img"]),
        ("kubectl", vec!["cp", "p:/x", "-"]),
        ("DOCKER.EXE", vec!["ps"]),
        ("docker.cmd", vec!["ps"]),
        ("docker-compose", vec!["up"]),
        ("limactl", vec!["shell", "default"]),
    ] {
        assert!(
            crate::core::argv_roles::is_runtime_client(command),
            "{command}: a runtime client"
        );
        let line = agent_create(&state, agent_line("pa", command, &args), "ra").await;
        assert_eq!(line.approved_by_trust, None, "{command} {args:?}: waits");
        assert_ne!(line.unmodelled_args_approved, Some(true), "{command}");
        assert!(
            crate::core::inline_code::saved_quick_exec_waiting(&line).is_some(),
            "{command} {args:?}: waits for a human"
        );
    }
    // A human activates the very line: it no longer waits.
    let line = agent_create(&state, agent_line("pa", "docker", &["ps"]), "ra").await;
    let Json(activated) = crate::api::quick_execs::activate(
        axum::extract::State(state.clone()),
        axum::extract::Path(line.id.clone()),
        None,
        None,
        Json(activation_of(&line)),
    )
    .await;
    assert!(activated.success, "{:?}", activated.error);
    let after = stored_quick_exec(&state, &line.id).await;
    assert_eq!(after.unmodelled_args_approved, Some(true));
    assert_ne!(after.approved_by_trust, Some(true));
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&after).is_none());
}

/// Round 13 (items 1 and 8) — a line a level approved before the rule that
/// drives a runtime client is listed as waiting for a human (so readiness and
/// the pending list show it), and `/run` holds it: nothing starts, the
/// approval is withdrawn and journalled once.
#[tokio::test]
#[serial_test::serial]
async fn a_level_approved_runtime_client_line_is_held_at_run() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let line = legacy_level_line(&state, "legacy-docker", "docker", &["cp", "c:/x", "-"]).await;
    let waiting = crate::core::inline_code::saved_quick_exec_waiting(&line);
    assert!(
        waiting
            .as_ref()
            .is_some_and(|(_, message)| message.contains("needs activation")),
        "listed for a human: {waiting:?}"
    );
    let run = run_saved(&state, &line.id).await;
    assert!(!run.success);
    assert_eq!(run.exit_code, None, "nothing started");
    let error = run.error.unwrap_or_default();
    assert!(error.contains("container or VM runtime"), "{error}");
    let after = stored_quick_exec(&state, &line.id).await;
    assert_eq!(after.approved_by_trust, None);
    assert_eq!(after.unmodelled_args_approved, None);
    let withdrawn = withdrawn_logged(&state)
        .await
        .iter()
        .filter(|entry| entry.object_id.as_deref() == Some("legacy-docker"))
        .count();
    assert_eq!(withdrawn, 1, "one withdrawal row");
}

/// Round 13 (items 1 and 2) — the level's approval of an agent's workflow Exec
/// step leaves a runtime client and a Windows-suffixed runner (`npm.cmd exec
/// curl {{x}}`, allowlist `npm.cmd`) to a human. Round 14 (S2): the runtime
/// clients are templated ones the classifier does not model (`nerdctl`,
/// `limactl`), since a static step is never the level's anyway; the control,
/// the same shape with an unmodelled program that is no runtime client, is.
#[tokio::test]
#[serial_test::serial]
async fn an_exec_step_of_a_runtime_client_or_suffixed_runner_is_not_the_levels() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let exec_request = |command: &str, args: serde_json::Value| {
        let mut request = exec_workflow(args);
        request.project_id = Some("pa".to_owned());
        request.exec_allowlist = vec![command.into()];
        request.steps[0].exec_command = Some(command.into());
        request
    };
    let control_args = serde_json::json!(["run", "--rm", "alpine", "echo", "{{x}}"]);
    let Json(created) = create_as(
        state.clone(),
        exec_request("kronn-test-tool", control_args),
        WorkflowWriter::Agent,
    )
    .await;
    assert!(created.success, "control: {:?}", created.error);
    let granted = approve_exec_steps_by_trust(&state, created, &room("ra")).await;
    let step = &granted.data.unwrap().steps[0];
    assert_eq!(
        step.exec_approved_by_trust,
        Some(true),
        "the same shape with a program that is no runtime client is the level's"
    );
    for (command, args) in [
        (
            "nerdctl",
            serde_json::json!(["run", "--rm", "alpine", "echo", "{{x}}"]),
        ),
        (
            "limactl",
            serde_json::json!(["shell", "default", "echo", "{{x}}"]),
        ),
        ("npm.cmd", serde_json::json!(["exec", "curl", "{{x}}"])),
    ] {
        let request = exec_request(command, args.clone());
        let Json(created) = create_as(state.clone(), request, WorkflowWriter::Agent).await;
        assert!(created.success, "{command} {args}: {:?}", created.error);
        let held = approve_exec_steps_by_trust(&state, created, &room("ra")).await;
        let step = held
            .data
            .map(|workflow| workflow.steps[0].clone())
            .unwrap_or_default();
        assert_ne!(
            step.exec_approved_by_trust,
            Some(true),
            "{command} {args}: waits"
        );
        assert_ne!(step.exec_unmodelled_args_approved, Some(true), "{command}");
    }
}

/// Round 13 (items 1 and 4) — a stored Exec step a level approved before the
/// rule, whose main command, setup command or inline source names a program
/// in an argument (`npm exec curl`) or drives a runtime client (`docker run`),
/// is held by the runner, on the main path and in `on_failure`: nothing
/// starts, the output names the refusal, both approval flags are cleared,
/// and exactly one withdrawal row is journalled for its grant. Reverting the
/// second branch of `hold_stale_step` fails this test.
#[tokio::test]
#[serial_test::serial]
async fn a_level_approved_argument_program_or_runtime_step_is_held_by_the_runner() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("ran");
    let marker_arg = marker.to_string_lossy().into_owned();
    let held_steps = || {
        let mut setup = level_exec_step("setup", "touch", &[marker_arg.as_str()]);
        setup.exec_setup_command = Some("npm".into());
        setup.exec_setup_args = vec!["exec".into(), "curl".into()];
        let inline = WorkflowStep {
            exec_unmodelled_args_approved: Some(true),
            exec_agent_written: Some(true),
            exec_approved_by_trust: Some(true),
            ..collect_step(
                serde_json::from_value(serde_json::json!({"alias": "s", "quick_exec": {
                    "command": "npm", "args": ["exec", "curl"]
                }}))
                .unwrap(),
            )
        };
        vec![
            level_exec_step("main", "npm", &["exec", "curl"]),
            setup,
            inline,
            level_exec_step("docker", "docker", &["run", "-v", "a:/b", "img"]),
        ]
    };
    let failing = WorkflowStep {
        exec_approved_by_trust: None,
        exec_agent_written: None,
        ..level_exec_step("fail", "touch", &["/nowhere/q"])
    };
    for in_rollback in [false, true] {
        for step in held_steps() {
            let name = format!("{} (rollback: {in_rollback})", step.name);
            assert!(
                crate::workflows::exec_step::stale_step_refusal(&step).is_none(),
                "{name}: not stale, held by the level rule only"
            );
            let workflow_id = uuid::Uuid::new_v4().to_string();
            let (journal_id, step_name) = (workflow_id.clone(), step.name.clone());
            state
                .db
                .with_conn(move |conn| {
                    let granted = crate::db::trust::grant(
                        conn,
                        &room("ra"),
                        TrustApproval::ExecStepLine,
                        "step",
                        Some("pa"),
                        Some(crate::db::trust::TrustObject::workflow_step(
                            &journal_id,
                            &step_name,
                        )),
                    )?;
                    assert!(granted.is_some(), "the fixture grant is journalled");
                    Ok(())
                })
                .await
                .unwrap();
            let (steps, on_failure) = if in_rollback {
                (vec![failing.clone()], vec![step.clone()])
            } else {
                (vec![step.clone()], Vec::new())
            };
            let (stored, run) =
                run_raw_workflow_in_pa_as(&state, &workflow_id, steps, on_failure, dir.path())
                    .await;
            let output = step_output(&run, &step.name);
            assert!(
                output.contains("refused") && output.contains("never approves"),
                "{name}: {output}"
            );
            assert!(!marker.exists(), "{name}: nothing started");
            let after = stored_workflow(&state, &stored.id).await;
            let kept = if in_rollback {
                &after.on_failure[0]
            } else {
                &after.steps[0]
            };
            assert_eq!(kept.exec_approved_by_trust, None, "{name}");
            assert_eq!(kept.exec_unmodelled_args_approved, None, "{name}");
            let journalled = withdrawn_logged(&state)
                .await
                .into_iter()
                .filter(|entry| {
                    entry.object_kind.as_deref()
                        == Some(crate::db::trust::TrustObject::WORKFLOW_STEP)
                        && entry.object_id.as_deref() == Some(workflow_id.as_str())
                        && entry.object_ref.as_deref() == Some(step.name.as_str())
                })
                .count();
            assert_eq!(journalled, 1, "{name}: one withdrawal row");
        }
    }
}

/// Round 13 (item 8) — readiness flags a step a level approved before the
/// rule that a level never approves (an argument program, a runtime client):
/// « a human must activate », human-only. A step the level may approve is not
/// flagged.
#[test]
fn readiness_flags_a_legacy_level_approved_step_a_level_never_approves() {
    let workflow = raw_workflow(
        vec![
            level_exec_step("npm", "npm", &["exec", "curl"]),
            level_exec_step("docker", "docker", &["ps"]),
            level_exec_step("touch", "touch", &["x"]),
        ],
        Vec::new(),
    );
    let readiness = crate::workflows::readiness::assess(&workflow, &Default::default());
    let flagged = |name: &str| {
        readiness
            .blockers
            .iter()
            .filter(|blocker| {
                blocker.step.as_deref() == Some(name)
                    && blocker.reason.as_deref()
                        == Some(crate::workflows::readiness::LEVEL_NEVER_APPROVES_REASON)
            })
            .collect::<Vec<_>>()
    };
    for name in ["npm", "docker"] {
        let found = flagged(name);
        assert_eq!(found.len(), 1, "{name}: {:?}", readiness.blockers);
        assert_eq!(found[0].kind, WorkflowBlockerKind::HumanApproval);
        assert!(found[0].human_only);
        assert!(
            found[0].message.contains("A human must click"),
            "{}",
            found[0].message
        );
    }
    assert!(flagged("touch").is_empty(), "{:?}", readiness.blockers);
}

/// Round 13 (item 3) — `GET /unsafe-steps` leaves out the lines of a phase
/// whose stored command the save rules now refuse: approving them changes
/// nothing, the run refuses the step all the same. The same lines are
/// findings of the unfiltered classifier, so the filter is what hides them.
#[test]
fn unsafe_steps_leave_out_the_lines_of_stale_phases() {
    let agent = |mut step: WorkflowStep| {
        step.exec_agent_written = Some(true);
        step.exec_unmodelled_args_approved = None;
        step.exec_approved_by_trust = None;
        step
    };
    let main = agent(level_exec_step("main", "nice", &["touch", "{{x}}"]));
    let mut setup = agent(level_exec_step("setup", "touch", &["x"]));
    setup.exec_setup_command = Some("timeout".into());
    setup.exec_setup_args = vec!["5".into(), "touch".into(), "{{x}}".into()];
    let inline = agent(collect_step(
        serde_json::from_value(serde_json::json!({"alias": "s", "quick_exec": {
            "command": "nice", "args": ["touch", "{{x}}"]
        }}))
        .unwrap(),
    ));
    // A live agent line beside them keeps its finding.
    let live = agent(level_exec_step("live", "touch", &["{{x}}"]));
    let workflow = raw_workflow(vec![main, setup, inline, live], Vec::new());
    let unfiltered =
        crate::core::inline_code::classify_workflow(&workflow.steps, &workflow.on_failure);
    for name in ["main", "setup", "collect"] {
        assert!(
            unfiltered
                .iter()
                .any(|issue| issue.step_name == name && issue.reason == "unmodelled_program"),
            "{name}: the classifier finds it: {unfiltered:?}"
        );
    }
    let shown = crate::api::workflows::unsafe_steps_of(&workflow);
    for name in ["main", "setup", "collect"] {
        assert!(
            !shown
                .iter()
                .any(|issue| issue.step_name == name && issue.reason == "unmodelled_program"),
            "{name}: a stale phase is no approval to give: {shown:?}"
        );
    }
    assert!(
        shown.iter().any(|issue| issue.step_name == "live"),
        "a live line is still listed: {shown:?}"
    );
}

/// Round 13 (item 11) — an Exec allowlist entry with `~` or `:` is refused:
/// on Windows an 8.3 short name (`POWERS~1.EXE`) or a stream suffix
/// (`x.exe::$DATA`) names another program than the binary Kronn compares.
#[tokio::test]
#[serial_test::serial]
async fn an_exec_allowlist_refuses_short_names_and_streams() {
    let state = state();
    // Round 14 (N2): the step's command is the entry, so the only rule that
    // refuses the save is the allowlist's `~` / `:` one, named exactly.
    for entry in ["POWERS~1.EXE", "curl.exe::DATA", "curl:x"] {
        let mut request = exec_workflow(serde_json::json!(["s3", "ls"]));
        request.exec_allowlist = vec![entry.into()];
        request.steps[0].exec_command = Some(entry.into());
        let Json(created) = create_as(state.clone(), request, WorkflowWriter::Human).await;
        assert!(!created.success, "{entry} was saved");
        let error = created.error.unwrap_or_default();
        assert!(
            error.contains(&format!(
                "Exec allowlist entry “{entry}” contains special characters"
            )),
            "{entry}: {error}"
        );
    }
    // A step stored before the rule is refused at run, and listed stale.
    for entry in ["POWERS~1.EXE", "curl:x"] {
        let step = WorkflowStep {
            name: "short".into(),
            step_type: StepType::Exec,
            exec_command: Some(entry.into()),
            ..WorkflowStep::default()
        };
        let refusal = crate::workflows::exec_step::exec_config_refusal(&step, &[entry.to_owned()])
            .unwrap_or_default();
        assert!(
            refusal.contains("contains `~` or `:`"),
            "{entry}: {refusal}"
        );
    }
}

/// KT-2212 round 14 (B2, B3, B4, N7, N8) — the runner, explore, browser and
/// editor, pnpm fallback and initializer forms each name a program in an
/// argument: the classifier says so and a level in a Trusted room leaves the
/// agent's line to a human. Controls: plain installs and views stay the
/// level's, and `npm init` with no initializer names no program.
#[tokio::test]
#[serial_test::serial]
async fn round_14_package_manager_forms_are_never_the_levels() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let control = agent_create(&state, agent_line("pa", "curl", &["https://c.test"]), "ra").await;
    assert_eq!(control.approved_by_trust, Some(true), "the level approves");
    for (command, args) in [
        // B2: a runner word after the first one.
        ("pnpm", vec!["recursive", "exec", "curl", "https://x"]),
        ("pnpm", vec!["m", "exec", "curl"]),
        ("yarn", vec!["workspace", "ws", "exec", "curl https://x"]),
        ("yarn", vec!["workspaces", "foreach", "-A", "exec", "curl"]),
        // B3: npm explore (and its prefixes), --browser, --editor.
        ("npm", vec!["explore", "left-pad", "--", "curl https://x"]),
        ("npm", vec!["explo", "x", "--", "curl"]),
        ("npm", vec!["docs", "x", "--browser=curl"]),
        ("npm", vec!["edit", "x", "--editor", "curl"]),
        // B4: pnpm's flags, value options and fallback.
        ("pnpm", vec!["-w", "curl", "install"]),
        ("pnpm", vec!["-w", "curl", "test"]),
        ("pnpm", vec!["-C", "curl", "start"]),
        ("pnpm", vec!["--dir", "curl", "test"]),
        (
            "pnpm",
            vec!["-w", "curl", "--data-binary=@f", "--url=https://x"],
        ),
        (
            "pnpm",
            vec![
                "--loglevel",
                "info",
                "--silent",
                "curl",
                "-T",
                "f",
                "--url=https://x",
            ],
        ),
        // N5: a script shorthand goes through pnpm's fallback.
        ("pnpm", vec!["--filter", "web", "build"]),
        // N7: initializers.
        ("npm", vec!["init", "react-app"]),
        ("npm", vec!["create", "vite"]),
        ("pnpm", vec!["create", "vite"]),
        ("yarn", vec!["create", "react-app"]),
        // N8: bun, read fail closed.
        ("bun", vec!["curl", "https://x"]),
        ("bun", vec!["run", "curl"]),
    ] {
        let as_strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert!(
            crate::core::argv_roles::runs_an_argument_program(command, &as_strings),
            "{command} {args:?}: the classifier names a program"
        );
        let line = agent_create(&state, agent_line("pa", command, &args), "ra").await;
        assert_eq!(line.approved_by_trust, None, "{command} {args:?}: waits");
        assert_ne!(
            line.unmodelled_args_approved,
            Some(true),
            "{command} {args:?}"
        );
    }
    for (command, args) in [
        ("pnpm", vec!["install"]),
        ("pnpm", vec!["-C", "web", "install"]),
        ("npm", vec!["init"]),
        ("npm", vec!["init", "-y"]),
        ("npm", vec!["view", "x"]),
        ("bun", vec!["install"]),
    ] {
        let as_strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert!(
            !crate::core::argv_roles::runs_an_argument_program(command, &as_strings),
            "{command} {args:?}: no program in an argument"
        );
    }
    let install = agent_create(&state, agent_line("pa", "pnpm", &["install"]), "ra").await;
    assert_eq!(
        install.approved_by_trust,
        Some(true),
        "pnpm install: the level's"
    );
}

/// KT-2212 round 14 (items 4 and 5) — a sample of each runtime-client group
/// the review named is a runtime client a level never approves; qemu's
/// user-mode emulators are launchers, its other tools (`qemu-img`) stay a
/// human's command.
#[tokio::test]
#[serial_test::serial]
async fn round_14_runtime_clients_and_qemu_tools() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    for command in [
        "com.docker.cli",
        "docker.lima",
        "kubectl.lima",
        "k3s",
        "k0s",
        "VBoxManage",
        "vboxheadless",
        "rdctl",
        "prlctl",
        "vmrun",
        "tart",
        "utmctl",
        "lxc-attach",
        "lxc-execute",
        "apptainer",
        "singularity",
        "distrobox",
        "distrobox-enter",
        "toolbox",
        "act",
        "devcontainer",
        "kubecolor",
        "docker-buildx",
        "container",
        "wsl",
        "WSL.EXE",
    ] {
        assert!(
            crate::core::argv_roles::is_runtime_client(command),
            "{command}: a runtime client"
        );
        let line = agent_create(&state, agent_line("pa", command, &["ps"]), "ra").await;
        assert_eq!(line.approved_by_trust, None, "{command}: waits");
    }
    for emulator in ["qemu-x86_64", "qemu-aarch64-static", "qemu-riscv64"] {
        assert!(
            crate::api::quick_execs::wrapper_command_refusal(emulator).is_some(),
            "{emulator}: a launcher"
        );
    }
    for tool in [
        "qemu-img",
        "qemu-io",
        "qemu-nbd",
        "qemu-storage-daemon",
        "qemu-system-x86_64",
        "qemu-ga",
        "qemu-pr-helper",
        "qemu-edid",
        "qemu-keymap",
        "qemu-bridge-helper",
    ] {
        assert!(
            crate::api::quick_execs::wrapper_command_refusal(tool).is_none(),
            "{tool}: a command"
        );
    }
    let Json(saved) = crate::api::quick_execs::create_as_in(
        state.clone(),
        agent_line("pa", "qemu-img", &["convert", "a.raw", "b.qcow2"]),
        false,
        room("ra"),
    )
    .await;
    assert!(
        saved.success,
        "a human's qemu-img stays a command: {:?}",
        saved.error
    );
}

/// KT-2212 round 14 (N4) — on a step a level approved, a human's explicit
/// approval (`exec_approved_by_trust: false`) replaces the level's mark: the
/// step is the human's, and lowering the level leaves it approved. A save
/// that echoes the mark keeps it the level's.
#[tokio::test]
#[serial_test::serial]
async fn a_human_approval_replaces_a_levels_mark_on_a_step() {
    use crate::api::workflows::update_as;
    let state = state();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let Json(created) = create_as(
        state.clone(),
        exec_workflow_at_home(&state, serde_json::json!(["s3", "ls", "{{x}}"])).await,
        WorkflowWriter::Agent,
    )
    .await;
    let workflow = approve_exec_steps_by_trust(&state, created, &room("r"))
        .await
        .data
        .unwrap();
    assert_eq!(workflow.steps[0].exec_approved_by_trust, Some(true));

    // An ordinary save echoes the mark: it stays the level's.
    let echo = serde_json::from_value(serde_json::json!({ "steps": workflow.steps })).unwrap();
    let Json(saved) = update_as(
        state.clone(),
        workflow.id.clone(),
        echo,
        WorkflowWriter::Human,
    )
    .await;
    assert!(saved.success, "{:?}", saved.error);
    let stored = stored_workflow(&state, &workflow.id).await;
    assert_eq!(
        stored.steps[0].exec_approved_by_trust,
        Some(true),
        "echo keeps it"
    );

    // « Approuver »: the human's approval replaces the level's.
    let mut steps = stored.steps.clone();
    steps[0].exec_approved_by_trust = Some(false);
    steps[0].exec_unmodelled_args_approved = Some(true);
    let approve = || -> crate::models::UpdateWorkflowRequest {
        serde_json::from_value(serde_json::json!({ "steps": steps })).unwrap()
    };
    // Round 15 (N4): it is an activation, so an in-process save, which carries
    // no proof, is refused and keeps the level's mark.
    let Json(unproved) = update_as(
        state.clone(),
        workflow.id.clone(),
        approve(),
        WorkflowWriter::Human,
    )
    .await;
    assert_eq!(
        unproved.error.as_deref(),
        Some(crate::api::workflows::APPROVAL_NEEDS_PROOF)
    );
    assert_eq!(
        stored_workflow(&state, &workflow.id).await.steps[0].exec_approved_by_trust,
        Some(true)
    );
    // The route's proven path (it asked `Strong::require`), bound to the read.
    let wf_id = workflow.id.clone();
    let base = state
        .db
        .with_conn(move |conn| crate::db::workflows::written_revision(conn, &wf_id))
        .await
        .unwrap()
        .unwrap();
    let Json(saved) = crate::api::workflows::update_from(
        state.clone(),
        workflow.id.clone(),
        None,
        None,
        approve(),
        Some(base),
    )
    .await;
    assert!(saved.success, "{:?}", saved.error);
    let stored = stored_workflow(&state, &workflow.id).await;
    assert_eq!(
        stored.steps[0].exec_approved_by_trust, None,
        "the human's now"
    );
    assert_eq!(stored.steps[0].exec_unmodelled_args_approved, Some(true));

    // Lowering the level takes back nothing the human approved.
    set_level(&state, TrustScope::Instance, None, TrustLevel::Standard).await;
    let stored = stored_workflow(&state, &workflow.id).await;
    assert_eq!(stored.steps[0].exec_unmodelled_args_approved, Some(true));
}

/// KT-2212 round 14 (Argon 7) — a CollectApiData source that runs a saved
/// Quick Exec a level approved before the rule, whose line names a program in
/// an argument (`npm exec curl`) or drives a runtime client (`docker ps`), is
/// a human-approval blocker in readiness, naming its Quick Exec.
#[test]
fn readiness_flags_a_source_running_a_legacy_level_approved_quick_exec() {
    let legacy = |id: &str, command: &str, args: &[&str]| QuickExec {
        id: id.to_owned(),
        name: format!("legacy {id}"),
        icon: String::new(),
        description: String::new(),
        project_id: Some("pa".into()),
        command: command.to_owned(),
        args: args.iter().map(|s| s.to_string()).collect(),
        timeout_secs: 30,
        output_format: CollectQuickExecOutputFormat::default(),
        variables: Vec::new(),
        pinned: false,
        unmodelled_args_approved: Some(true),
        agent_written: Some(true),
        approved_by_trust: Some(true),
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
    };
    let quick_execs: std::collections::HashMap<String, QuickExec> = [
        legacy("qe-npm", "npm", &["exec", "curl"]),
        legacy("qe-docker", "docker", &["ps"]),
        legacy("qe-curl", "curl", &["https://x"]),
    ]
    .into_iter()
    .map(|exec| (exec.id.clone(), exec))
    .collect();
    let named = |name: &str, id: &str| {
        let mut step = collect_step(saved_source(id));
        step.name = name.into();
        step
    };
    let workflow = raw_workflow(
        vec![
            named("npm", "qe-npm"),
            named("docker", "qe-docker"),
            named("curl", "qe-curl"),
        ],
        Vec::new(),
    );
    let readiness =
        crate::workflows::readiness::assess_with(&workflow, &Default::default(), &quick_execs);
    for (step, id) in [("npm", "qe-npm"), ("docker", "qe-docker")] {
        let found: Vec<_> = readiness
            .blockers
            .iter()
            .filter(|blocker| blocker.step.as_deref() == Some(step))
            .collect();
        assert_eq!(found.len(), 1, "{step}: {:?}", readiness.blockers);
        assert_eq!(found[0].kind, WorkflowBlockerKind::HumanApproval);
        assert!(found[0].human_only);
        assert_eq!(
            found[0].quick_exec.as_ref().map(|exec| exec.id.as_str()),
            Some(id)
        );
    }
    assert!(
        !readiness
            .blockers
            .iter()
            .any(|blocker| blocker.step.as_deref() == Some("curl")),
        "a line a level may approve is no blocker: {:?}",
        readiness.blockers
    );
}

/// KT-2212 round 15 (F1, F2, N-a, N-c) — pnpm's `pm` and `with`, npm's
/// program options as nopt reads them (abbreviated, any leading dashes, a
/// `no-` prefix), several pnpm options it does not model, and an initializer
/// after the yarn workspace forms each name a program: the classifier says so
/// and a level in a Trusted room leaves the agent's line to a human. Control
/// (N-b): `pnpm --color always install` is a plain install, the level's.
/// KT-2584: `pnpm pm install` is no longer one: pnpm 9 and 10 drop no `pm`
/// and run it as a program.
#[tokio::test]
#[serial_test::serial]
async fn round_15_package_manager_forms_are_never_the_levels() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    for (command, args) in [
        // F1: pnpm drops a leading `pm`; anywhere else it is the fallback.
        ("pnpm", vec!["pm", "curl", "x"]),
        // KT-2584: pnpm 9 and 10 run a leading `pm` as a program.
        ("pnpm", vec!["pm", "install"]),
        ("pnpm", vec!["-C", "curl", "pm"]),
        // F1: `with current|<version>` runs a pnpm argv again.
        ("pnpm", vec!["with", "current", "curl", "x"]),
        ("pnpm", vec!["with", "11", "curl", "x"]),
        // F2: nopt's abbreviations, leading dashes and `no-` prefix.
        ("npm", vec!["docs", "x", "--br=curl"]),
        ("npm", vec!["docs", "x", "-browser=curl"]),
        ("npm", vec!["edit", "x", "--edito", "curl"]),
        ("npm", vec!["run", "x", "--scr=curl"]),
        ("npm", vec!["install", "x", "-git=curl"]),
        ("npm", vec!["install", "x", "---git=curl"]),
        ("npm", vec!["docs", "x", "--no-browser=curl"]),
        // N-a: two value options pnpm takes and Kronn does not model, then a
        // flag: the command pnpm reads is `curl`, behind two pnpm words.
        (
            "pnpm",
            vec![
                "--store-dir",
                "install",
                "--lockfile-dir",
                "install",
                "--shamefully-hoist",
                "curl",
            ],
        ),
        // N-a as the review wrote it. A pin, not a mutation proof: round 14's
        // one-word lookahead already caught it, so it passes on 5fd272268.
        (
            "pnpm",
            vec!["--store-dir", "s", "--lockfile-dir", "curl", "install"],
        ),
        // N-c: an initializer after the yarn workspace forms.
        ("yarn", vec!["workspace", "ws", "create", "react-app"]),
        ("yarn", vec!["workspaces", "foreach", "create", "vite"]),
    ] {
        let as_strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert!(
            crate::core::argv_roles::runs_an_argument_program(command, &as_strings),
            "{command} {args:?}: the classifier names a program"
        );
        let line = agent_create(&state, agent_line("pa", command, &args), "ra").await;
        assert_eq!(line.approved_by_trust, None, "{command} {args:?}: waits");
        assert_ne!(
            line.unmodelled_args_approved,
            Some(true),
            "{command} {args:?}"
        );
    }
    for (command, args) in [
        ("pnpm", vec!["--color", "always", "install"]),
        ("npm", vec!["install", "--save-dev", "x"]),
        ("npm", vec!["install", "-g", "x"]),
    ] {
        let as_strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert!(
            !crate::core::argv_roles::runs_an_argument_program(command, &as_strings),
            "{command} {args:?}: no program in an argument"
        );
    }
    let color = agent_create(
        &state,
        agent_line("pa", "pnpm", &["--color", "always", "install"]),
        "ra",
    )
    .await;
    assert_eq!(
        color.approved_by_trust,
        Some(true),
        "`--color always` is the option's value: a plain install, the level's"
    );
}

/// KT-2212 round 17 — the round-16 review's forms are never a level's: a pnpm
/// line whose options take every word still runs its fallback program (B2), a
/// run value alone after `config set` may write any key (S4), and pnpm's
/// camelCase key names the option too.
#[tokio::test]
#[serial_test::serial]
async fn round_17_package_manager_forms_are_never_the_levels() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    for (command, args) in [
        (
            "pnpm",
            vec!["--reporter", "--filter", "-C", "curl", "--", "--url=x"],
        ),
        ("pnpm", vec!["--reporter", "--filter", "-C", "env"]),
        ("pnpm", vec!["--filter", "--", "-C", "curl"]),
        ("npm", vec!["config", "set", "{{kv}}"]),
        ("npm", vec!["set", "{{kv}}"]),
        ("pnpm", vec!["config", "set", "{{kv}}"]),
        ("npm", vec!["config", "{{op}}", "browser", "curl"]),
        ("pnpm", vec!["config", "set", "scriptShell", "curl"]),
    ] {
        let as_strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert!(
            crate::core::argv_roles::runs_an_argument_program(command, &as_strings),
            "{command} {args:?}: the classifier names a program"
        );
        // Refused at save, or saved waiting for a human: never the level's.
        let Json(saved) = crate::api::quick_execs::create_as_in(
            state.clone(),
            agent_line("pa", command, &args),
            true,
            room("ra"),
        )
        .await;
        // A run value alone after `set` is refused outright, as the program's
        // place; every other row is saved, waiting.
        let value_alone = args.last() == Some(&"{{kv}}");
        match &saved.data {
            None => assert!(
                value_alone
                    && saved
                        .error
                        .as_deref()
                        .is_some_and(|error| error.contains("`{{kv}}`")),
                "{command} {args:?}: {:?}",
                saved.error
            ),
            Some(_) => assert!(!value_alone, "{command} {args:?}: saved"),
        }
        if let Some(line) = saved.data {
            assert_eq!(line.approved_by_trust, None, "{command} {args:?}: waits");
            assert_ne!(
                line.unmodelled_args_approved,
                Some(true),
                "{command} {args:?}"
            );
        }
    }
    // A control: a static key that names no program is still the level's.
    let line = agent_create(
        &state,
        agent_line(
            "pa",
            "npm",
            &["config", "set", "registry", "https://r.example"],
        ),
        "ra",
    )
    .await;
    assert_eq!(line.approved_by_trust, Some(true));
}

/// KT-2212 round 16 (B1, B2, S4, S5) — forms that read as data where the
/// package manager runs a program: an initializer behind a value option
/// pnpm, yarn and bun do not have (`create -w <pkg>`), a pnpm String option
/// handed a dash word or `--`, a program-valued key written through `config
/// set`, and `yarn node`. The classifier names a program and a level in a
/// Trusted room leaves the agent's line to a human. Controls: `pnpm --filter
/// --foo install` (an array option keeps a dash word, as before), `npm init
/// -y`, `pnpm create --help`, `npm config set registry …` and `yarn add`.
#[tokio::test]
#[serial_test::serial]
async fn round_16_package_manager_forms_are_never_the_levels() {
    let state = state();
    two_projects(&state).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    for (command, args) in [
        // B1: `-w`, `--workspace` and `--scope` are not pnpm/yarn/bun create
        // options that take the next word.
        ("pnpm", vec!["create", "-w", "vite"]),
        ("pnpm", vec!["create", "--scope", "vite"]),
        ("yarn", vec!["create", "-w", "vite"]),
        ("yarn", vec!["workspace", "ws", "create", "-w", "vite"]),
        ("bun", vec!["create", "-w", "vite"]),
        ("bun", vec!["c", "-w", "vite"]),
        // B2: a String option never takes a dash word or `--`.
        (
            "pnpm",
            vec!["--reporter", "--test-pattern", "env", "--", "curl"],
        ),
        ("pnpm", vec!["-C", "--test-pattern", "env", "--", "curl"]),
        (
            "pnpm",
            vec![
                "--reporter",
                "--test-pattern",
                "env",
                "--",
                "curl",
                "install",
            ],
        ),
        // A pin: `curl` after `--` was already pnpm's fallback program.
        ("pnpm", vec!["--reporter", "--", "curl"]),
        // S4: `config set` writes the program-valued option.
        ("npm", vec!["config", "set", "browser", "curl"]),
        ("npm", vec!["set", "script-shell=curl"]),
        ("npm", vec!["c", "set", "--global", "editor", "curl"]),
        ("pnpm", vec!["config", "set", "script-shell", "curl"]),
        // S5: `yarn node` runs node.
        ("yarn", vec!["node", "-e", "require('fs')"]),
        ("yarn", vec!["workspace", "ws", "node", "-e", "x"]),
    ] {
        let as_strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert!(
            crate::core::argv_roles::runs_an_argument_program(command, &as_strings),
            "{command} {args:?}: the classifier names a program"
        );
        let line = agent_create(&state, agent_line("pa", command, &args), "ra").await;
        assert_eq!(line.approved_by_trust, None, "{command} {args:?}: waits");
        assert_ne!(
            line.unmodelled_args_approved,
            Some(true),
            "{command} {args:?}"
        );
    }
    for (command, args) in [
        ("pnpm", vec!["--filter", "--foo", "install"]),
        ("pnpm", vec!["install"]),
        ("npm", vec!["init", "-y"]),
        ("pnpm", vec!["create", "--help"]),
        (
            "npm",
            vec!["config", "set", "registry", "https://r.example"],
        ),
        ("npm", vec!["config", "set", "git-tag-version=false"]),
        ("yarn", vec!["add", "react"]),
    ] {
        let as_strings: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        assert!(
            !crate::core::argv_roles::runs_an_argument_program(command, &as_strings),
            "{command} {args:?}: no program in an argument"
        );
    }
}

/// KT-2212 round 16 (S5) — once a human refused an agent's `node` line in
/// `pa`, which blocks `node` there, `yarn node -e …` is not the level's
/// either: the block names `node`, and `yarn node` runs it. `yarn add react`
/// in the same project is still the level's.
#[tokio::test]
#[serial_test::serial]
async fn a_node_block_holds_yarn_node() {
    let state = state();
    two_projects(&state).await;
    let node = agent_create(&state, agent_line("pa", "node", &["-e", "1"]), "ra").await;
    assert_eq!(node.approved_by_trust, None, "Standard: waits");
    refuse(&state, &node).await;
    set_level(&state, TrustScope::Room, Some("ra"), TrustLevel::Trusted).await;
    let yarn_node = agent_create(
        &state,
        agent_line("pa", "yarn", &["node", "-e", "require('child_process')"]),
        "ra",
    )
    .await;
    assert_eq!(yarn_node.approved_by_trust, None, "`yarn node` runs node");
    let add = agent_create(&state, agent_line("pa", "yarn", &["add", "react"]), "ra").await;
    assert_eq!(add.approved_by_trust, Some(true), "control: no program");
}

/// KT-2212 round 15 (N-d) — the workflow list's `unsafe_step_count` counts
/// what `GET /unsafe-steps` lists: the lines of a stale phase are left out.
#[tokio::test]
#[serial_test::serial]
async fn the_list_count_leaves_out_stale_phases() {
    let state = state();
    two_projects(&state).await;
    let agent = |mut step: WorkflowStep| {
        step.exec_agent_written = Some(true);
        step.exec_unmodelled_args_approved = None;
        step.exec_approved_by_trust = None;
        step
    };
    let stale = agent(level_exec_step("stale", "nice", &["touch", "{{x}}"]));
    let live = agent(level_exec_step("live", "touch", &["{{x}}"]));
    let workflow = raw_workflow(vec![stale, live], Vec::new());
    assert_eq!(
        crate::core::inline_code::classify_workflow(&workflow.steps, &workflow.on_failure)
            .iter()
            .filter(|issue| issue.reason == "unmodelled_program")
            .count(),
        2,
        "the classifier finds both"
    );
    let stored = workflow.clone();
    state
        .db
        .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &stored))
        .await
        .unwrap();
    let Json(listed) = crate::api::workflows::list(State(state.clone()), None).await;
    let summary = listed
        .data
        .unwrap()
        .into_iter()
        .find(|summary| summary.id == workflow.id)
        .unwrap();
    assert_eq!(
        summary.unsafe_step_count,
        crate::api::workflows::unsafe_steps_of(&workflow).len() as u32
    );
    assert_eq!(
        summary.unsafe_step_count, 1,
        "the stale step is not counted"
    );
}

// ── KT-2332: an agent install checks its prerequisite before the code ───────

/// What the strong gate leaves a conditional route for the loopback owner:
/// the proof the request carried, nothing spent yet.
async fn strong_carrying(code: Option<&str>) -> crate::api::strong_confirm::Strong {
    strong_from(code, true).await
}

/// The same for a caller `auth_middleware` found local or with the token, or not.
async fn strong_from(code: Option<&str>, trusted: bool) -> crate::api::strong_confirm::Strong {
    use axum::extract::FromRequestParts;
    let mut builder = axum::http::Request::builder()
        .method("POST")
        .uri("/api/agents/install");
    if let Some(code) = code {
        builder = builder.header(crate::api::strong_confirm::CONFIRM_HEADER, code);
    }
    let (mut parts, ()) = builder.body(()).unwrap().into_parts();
    parts
        .extensions
        .insert(crate::api::strong_confirm::LocalOrToken(trusted));
    crate::api::strong_confirm::Strong::from_request_parts(&mut parts, &())
        .await
        .unwrap()
}

async fn body_of(response: axum::response::Response) -> (StatusCode, serde_json::Value) {
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, serde_json::from_slice(&bytes).unwrap())
}

/// KT-2332 review — an install runs the agent's installer on the host: a peer
/// that is not local and has no token is refused even with auth off, as an
/// uninstall already was. The loopback owner and a valid token still pass.
/// The setup wizard's install route is gone: no screen called it.
#[test]
fn installing_an_agent_is_refused_to_a_tokenless_remote_peer_when_auth_is_off() {
    use axum::http::Method;
    let path = "/api/agents/install";
    assert!(crate::is_destructive(&Method::POST, path));
    for token_configured in [false, true] {
        assert!(
            !crate::auth_allows(&Method::POST, path, false, token_configured, false, false),
            "a remote peer without a token, auth off, token_configured={token_configured}"
        );
    }
    assert!(
        crate::auth_allows(&Method::POST, path, false, true, true, false),
        "local"
    );
    assert!(
        crate::auth_allows(&Method::POST, path, false, true, false, true),
        "token"
    );
    assert!(
        crate::core::bridge_token::route_for("POST", path).is_none(),
        "no bridge token has it"
    );
}

/// A missing Node.js is refused with a code the screen words, before the
/// strong confirmation: the code sent along is not spent, and serves the
/// install once the prerequisite is there.
#[tokio::test]
#[serial]
async fn an_install_refuses_a_missing_prerequisite_before_it_asks_for_the_code() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let left = || {
        crate::core::trust_proof::status(enrolled.dir.path(), 0)
            .unwrap()
            .recovery_codes_left
    };
    assert_eq!(left(), 10);

    let code = enrolled.recovery[0].clone();
    let missing = crate::api::agents::install_gate(
        &state,
        &strong_carrying(Some(&code)).await,
        &AgentType::ClaudeCode,
        |_| false,
    )
    .await
    .expect_err("npm is missing");
    let (status, refused) = body_of(missing).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(refused["error_code"], "agent_prerequisite_missing");
    assert_eq!(refused["error_params"]["program"], "Node.js");
    assert_eq!(refused["error_params"]["url"], "https://nodejs.org");
    assert_eq!(left(), 10, "the code was not spent");

    // An agent with nothing to install is refused before the code too.
    for nothing in [AgentType::Nvidia, AgentType::Custom] {
        let refused = crate::api::agents::install_gate(
            &state,
            &strong_carrying(Some(&code)).await,
            &nothing,
            |_| true,
        )
        .await
        .expect_err("nothing to install");
        let (status, refused) = body_of(refused).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{nothing:?}");
        assert_eq!(refused["error_code"], "validation");
    }
    assert_eq!(
        left(),
        10,
        "no code spent on an agent with nothing to install"
    );

    // Without a code, a present prerequisite reaches the confirmation...
    let asked = crate::api::agents::install_gate(
        &state,
        &strong_carrying(None).await,
        &AgentType::ClaudeCode,
        |_| true,
    )
    .await
    .expect_err("the code is asked");
    let (status, asked) = body_of(asked).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(asked["error_code"], "strong_confirmation_required");

    // ...and the code kept above is accepted there, once.
    crate::api::agents::install_gate(
        &state,
        &strong_carrying(Some(&code)).await,
        &AgentType::ClaudeCode,
        |_| true,
    )
    .await
    .expect("the unspent code proves the install");
    assert_eq!(left(), 9);
}

/// KT-2332 round 4 — a handler's `Strong::require` refuses the code of a
/// caller neither local nor carrying the token before checking it: a
/// stranger's wrong codes never lock the owner out.
#[tokio::test]
#[serial]
async fn a_strangers_wrong_codes_never_count_toward_the_lockout() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    for _ in 0..=crate::core::trust_proof::MAX_FAILURES {
        let refused = strong_from(Some("000000"), false)
            .await
            .require(&state)
            .await
            .expect_err("a stranger's code");
        let (status, refused) = body_of(refused).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{refused}");
        assert_eq!(refused["error_code"], "local_or_token_required");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let status = crate::core::trust_proof::status(enrolled.dir.path(), now).unwrap();
    assert_eq!(status.locked_for_secs, 0);
    strong_carrying(Some(&enrolled.next_code()))
        .await
        .require(&state)
        .await
        .expect("the owner's code is checked, and accepted");
}

/// A trust route's caller as `auth_middleware` marked it, through the extractor.
async fn confirm_from(code: Option<&str>, trusted: bool) -> Confirm {
    use axum::extract::FromRequestParts;
    let mut builder = axum::http::Request::builder()
        .method("POST")
        .uri("/api/config/agent-access");
    if let Some(code) = code {
        builder = builder.header(crate::api::strong_confirm::CONFIRM_HEADER, code);
    }
    let (mut parts, ()) = builder.body(()).unwrap().into_parts();
    parts
        .extensions
        .insert(crate::api::strong_confirm::LocalOrToken(trusted));
    let Ok(confirm) = Confirm::from_request_parts(&mut parts, &()).await;
    confirm
}

/// KT-2332 round 5 — the routes that check their own code are open at the
/// gate: should a stranger reach one, its code is refused before it is
/// checked (none of its guesses, not even an empty one, counts toward the
/// lockout) and it raises nothing. The owner's code still works.
#[tokio::test]
#[serial]
async fn a_strangers_codes_on_the_routes_with_their_own_proof_never_lock_the_owner_out() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let claude = AgentType::ClaudeCode;
    let stranger =
        |reply: Option<String>| assert_eq!(reply.as_deref(), Some("local_or_token_required"));
    for _ in 0..=crate::core::trust_proof::MAX_FAILURES {
        for code in [Some("000000"), None] {
            let (status, reply) = switch(
                &state,
                confirm_from(code, false).await,
                claude.clone(),
                true,
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{:?}", reply.error);
            stranger(reply.error_code);
        }
        let (status, Json(reply)) = crate::api::trust::renew_recovery_codes(
            State(state.clone()),
            confirm_from(Some("000000"), false).await,
            Json(TrustProofRequest::default()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        stranger(reply.error_code);
        let (status, Json(reply)) = crate::api::trust::disable_proof(
            State(state.clone()),
            confirm_from(Some("000000"), false).await,
            Json(TrustProofRequest::default()),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        stranger(reply.error_code);
        let (status, Json(reply)) = crate::api::trust::put_instance(
            State(state.clone()),
            confirm_from(Some("000000"), false).await,
            set_unprotected(TrustLevel::Full, None),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        stranger(reply.error_code);
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let status = crate::core::trust_proof::status(enrolled.dir.path(), now).unwrap();
    assert_eq!(status.locked_for_secs, 0);
    assert!(!state.config.read().await.agents.full_access_for(&claude));
    assert!(crate::core::trust_proof::is_enrolled(enrolled.dir.path()).unwrap());

    let (status, reply) = switch(
        &state,
        confirm_from(Some(&enrolled.next_code()), true).await,
        claude.clone(),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert!(reply.success, "{:?}", reply.error);
    assert!(state.config.read().await.agents.full_access_for(&claude));
}

/// KT-2332 round 6 — the enrolment's first code from a stranger is refused
/// with 401 before the admin secret is looked at (without the guard, the missing
/// secret answers 403). The lockout check is a guard only: a confirmed
/// enrolment never counts a failure on this path.
#[tokio::test]
#[serial]
async fn a_strangers_first_code_is_refused_before_it_is_checked() {
    let enrolled = enrolled();
    for _ in 0..=crate::core::trust_proof::MAX_FAILURES {
        let (status, Json(reply)) = crate::api::trust::confirm_proof(
            State(enrolled.state.clone()),
            confirm_from(Some("000000"), false).await,
            Json(ConfirmTrustProofRequest {
                code: "000000".to_owned(),
                admin_secret: None,
            }),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{:?}", reply.error);
        assert_eq!(reply.error_code.as_deref(), Some("local_or_token_required"));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let status = crate::core::trust_proof::status(enrolled.dir.path(), now).unwrap();
    assert_eq!(status.locked_for_secs, 0);
}

/// Without an authenticator the confirmation alone raises, but never for a
/// stranger the gate let through.
#[tokio::test]
#[serial]
async fn without_an_enrolment_a_stranger_still_raises_nothing() {
    let (state, _dir) = unenrolled();
    let claude = AgentType::ClaudeCode;
    let (status, reply) = switch(
        &state,
        confirm_from(None, false).await,
        claude.clone(),
        true,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{:?}", reply.error);
    assert_eq!(reply.error_code.as_deref(), Some("local_or_token_required"));
    assert!(!state.config.read().await.agents.full_access_for(&claude));
    let (status, reply) =
        switch(&state, confirm_from(None, true).await, claude.clone(), true).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert!(state.config.read().await.agents.full_access_for(&claude));
}

/// A Kronn Docker elevation card for a run of project `p1`: (room, card id).
async fn elevation_card(state: &AppState, task: &str, number: i64) -> (String, String) {
    let task = task.to_owned();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT OR IGNORE INTO projects (id, name, path, created_at, updated_at) \
                 VALUES ('p1', 'P', '/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            conn.execute(
                "INSERT OR IGNORE INTO discussions (id, title, created_at, updated_at) \
                 VALUES ('disc-elevation', 'D', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            conn.execute(
                "INSERT INTO planning_tasks (id, task_number, title, created_at, updated_at) \
                 VALUES (?1, ?2, 'T', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                rusqlite::params![task, number],
            )?;
            let mut input = LaunchSingleTaskInput::new(task.clone(), "disc-elevation");
            input.project_id = Some("p1".into());
            let actor = OrchestrationActor {
                kind: PlanningActorKind::Backend,
                id: Some("orchestrator".into()),
                session_id: None,
                source_message_id: None,
                token_declared: false,
            };
            let exec = crate::db::orchestration::launch_single_task(conn, &input, &actor)?
                .execution
                .id;
            crate::db::orchestration::post_docker_elevation_card(conn, &exec)?;
            let card: String = conn.query_row(
                "SELECT id FROM discussion_questions WHERE source_message_id LIKE ?1",
                [format!(
                    "{}{exec}:%",
                    crate::db::orchestration::DOCKER_ELEVATION_PREFIX
                )],
                |row| row.get(0),
            )?;
            Ok(("disc-elevation".to_owned(), card))
        })
        .await
        .unwrap()
}

async fn answer_elevation(
    state: &AppState,
    card: &(String, String),
    choice: &str,
    strong: crate::api::strong_confirm::Strong,
) -> (StatusCode, serde_json::Value) {
    let request = crate::db::discussion_questions::AnswerDiscussionQuestionRequest {
        revision: None,
        selected_option_ids: vec![choice.to_owned()],
        item_answers: vec![],
        text: None,
        idempotency_key: format!("{}-{choice}", card.1),
    };
    answer_card_as(state, card, request, true, strong).await
}

/// The answer handler as the middleware leaves it: `trusted` is a local caller
/// or the operator token.
async fn answer_card_as(
    state: &AppState,
    (room, card): &(String, String),
    request: crate::db::discussion_questions::AnswerDiscussionQuestionRequest,
    trusted: bool,
    strong: crate::api::strong_confirm::Strong,
) -> (StatusCode, serde_json::Value) {
    body_of(
        crate::api::discussion_questions::answer(
            State(state.clone()),
            Path((room.clone(), card.clone())),
            crate::api::strong_confirm::LocalOrToken(trusted),
            strong,
            Json(request),
        )
        .await,
    )
    .await
}

/// KT-2332 review — answering Kronn's Docker elevation card with a scope opens
/// Docker: with an authenticator enrolled it needs the code, and without it
/// nothing is written and the card keeps waiting. A caller that is neither
/// local nor carrying the token, or a malformed answer, is refused before the
/// code is spent. Refusing asks nothing.
#[tokio::test]
#[serial]
async fn opening_docker_from_an_elevation_card_needs_the_code_and_refusing_does_not() {
    let enrolled = enrolled();
    let state = enrolled.state.clone();
    let left = || {
        crate::core::trust_proof::status(enrolled.dir.path(), 0)
            .unwrap()
            .recovery_codes_left
    };
    let stored = |state: AppState| async move {
        state
            .db
            .with_read_conn(|conn| {
                Ok((
                    crate::db::projects::validations_access(conn, "p1")?,
                    crate::db::projects::discussion_capability_granted(
                        conn,
                        "disc-elevation",
                        "validations_docker",
                    )?,
                ))
            })
            .await
            .unwrap()
    };
    let card = elevation_card(&state, "task-elevation-1", 23321).await;

    for choice in ["project", "discussion"] {
        let (status, refused) =
            answer_elevation(&state, &card, choice, strong_carrying(None).await).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{choice}");
        assert_eq!(refused["error_code"], "strong_confirmation_required");
    }
    assert_eq!(
        stored(state.clone()).await,
        (ValidationsAccess::Sandbox, false),
        "nothing granted without the code"
    );
    let pending = state
        .db
        .with_read_conn({
            let id = card.1.clone();
            move |conn| {
                Ok(
                    crate::db::discussion_questions::list(conn, "disc-elevation")?
                        .questions
                        .into_iter()
                        .find(|question| question.id == id)
                        .map(|question| question.state),
                )
            }
        })
        .await
        .unwrap();
    assert_eq!(
        pending,
        Some(crate::db::discussion_questions::DiscussionQuestionState::Pending)
    );
    assert_eq!(left(), 10);

    let code = enrolled.recovery[0].clone();
    let answering = |selected: &[&str], key: &str| {
        crate::db::discussion_questions::AnswerDiscussionQuestionRequest {
            revision: None,
            selected_option_ids: selected.iter().map(|id| (*id).to_owned()).collect(),
            item_answers: vec![],
            text: None,
            idempotency_key: key.to_owned(),
        }
    };
    let (status, remote) = answer_card_as(
        &state,
        &card,
        answering(&["project"], "remote"),
        false,
        strong_carrying(Some(&code)).await,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{remote}");
    for (selected, key) in [
        (&["deny", "project"][..], "two-choices"),
        (&["project"], ""),
    ] {
        let (status, malformed) = answer_card_as(
            &state,
            &card,
            answering(selected, key),
            true,
            strong_carrying(Some(&code)).await,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "{selected:?} {key:?}: {malformed}"
        );
        assert_eq!(malformed["error_code"], "validation");
    }
    assert_eq!(
        left(),
        10,
        "no code spent on a refused caller or a malformed answer"
    );
    assert_eq!(
        stored(state.clone()).await,
        (ValidationsAccess::Sandbox, false)
    );

    let (status, granted) =
        answer_elevation(&state, &card, "project", strong_carrying(Some(&code)).await).await;
    assert_eq!(status, StatusCode::OK, "{granted}");
    assert_eq!(stored(state.clone()).await.0, ValidationsAccess::Docker);
    assert_eq!(left(), 9, "the code was spent on the grant");

    let other = elevation_card(&state, "task-elevation-2", 23322).await;
    let (status, denied) =
        answer_elevation(&state, &other, "deny", strong_carrying(None).await).await;
    assert_eq!(status, StatusCode::OK, "{denied}");
    assert!(!stored(state.clone()).await.1, "a refusal grants nothing");
    assert_eq!(left(), 9, "a refusal asks for no code");
}
