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
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let line = quick_exec("aws", &["s3", "ls", "{{bucket}}"]);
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
    let line = quick_exec("aws", &["s3", "ls", "{{bucket}}"]);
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
        quick_exec("aws", &["s3", "ls", "{{bucket}}", "--recursive"]),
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
    let Json(created) = create_as(state.clone(), exec_workflow(args), WorkflowWriter::Agent).await;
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
        exec_workflow(serde_json::json!(["s3", "ls", "{{x}}"])),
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
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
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
async fn a_human_save_never_carries_the_mark_and_a_changed_line_loses_it() {
    let state = state();
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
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
    assert_eq!(created.approved_by_trust, Some(true));

    // The mark is the server's: a request cannot forge it, an unchanged line keeps it.
    let mut same = quick_exec("aws", &["s3", "ls", "{{bucket}}"]);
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
    assert_eq!(kept.approved_by_trust, Some(true));

    // A human's edit of the line re-approves it as theirs, with no mark.
    let mut edited = quick_exec("aws", &["s3", "ls", "{{bucket}}", "--recursive"]);
    edited.unmodelled_args_approved = Some(true);
    let human = crate::api::quick_execs::update_as_in(
        state.clone(),
        created.id.clone(),
        edited,
        false,
        TrustOrigin::default(),
    )
    .await
    .0
    .data
    .unwrap();
    assert_eq!(human.unmodelled_args_approved, Some(true));
    assert_eq!(human.approved_by_trust, None);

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
        exec_workflow(serde_json::json!(["s3", "ls", "{{x}}"])),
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
        exec_workflow(serde_json::json!(["s3", "ls", "{{x}}"])),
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
    std::env::set_var("KRONN_DATA_DIR", dir.path());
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
#[tokio::test]
#[serial]
async fn a_host_without_a_sandbox_allows_a_level_but_the_acknowledgement_names_the_missing_protection(
) {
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
}

/// "Protect the Kronn vault from agents" off: the same acknowledgement is asked,
/// naming the setting.
#[tokio::test]
#[serial]
async fn with_the_vault_protection_off_the_raise_names_the_setting() {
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
    for refused in [None, Some(""), Some("kr-admin-not-the-secret")] {
        let (status, Json(body)) = enroll(refused).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused:?}");
        assert!(body.data.is_none());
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

fn pending_quick_exec() -> crate::api::quick_execs::PendingGrant {
    crate::api::quick_execs::PendingGrant {
        origin: room("r"),
        subject: "Quick Exec \u{ab} Collect AWS \u{bb}".into(),
        project_id: None,
    }
}

fn approved_item(id: &str) -> QuickExec {
    QuickExec {
        id: id.into(),
        name: "Collect AWS".into(),
        icon: "x".into(),
        description: String::new(),
        project_id: None,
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
        set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
        let mut saves = Vec::new();
        for n in 0..12 {
            let state = state.clone();
            saves.push(tokio::spawn(async move {
                let mut line = quick_exec("aws", &["s3", "ls", "{{bucket}}"]);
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
        exec_workflow(serde_json::json!(["s3", "ls", "{{x}}"])),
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
    set_level(&state, TrustScope::Instance, None, TrustLevel::Trusted).await;
    let mine = crate::api::quick_execs::create_as_in(
        state.clone(),
        quick_exec("aws", &["s3", "ls", "{{bucket}}"]),
        true,
        room("mine"),
    )
    .await
    .0
    .data
    .unwrap();
    let other = crate::api::quick_execs::create_as_in(
        state.clone(),
        quick_exec("aws", &["ec2", "describe", "{{id}}"]),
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
    set_level(state, TrustScope::Instance, None, TrustLevel::Trusted).await;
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
        exec_workflow(serde_json::json!(["s3", "ls", "{{x}}"])),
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
    state.config.write().await.encryption_secret = Some(crate::core::crypto::generate_secret());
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
                qp_id: "qp-held".into(),
                vars: Default::default(),
                agent: None,
                project_id: None,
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
                quick_exec("aws", &["s3", "ls", "{{bucket}}"]),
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
