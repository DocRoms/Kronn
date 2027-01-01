use axum::extract::{Path, State};
use axum::Json;

use super::*;
use crate::uptests::db__live_page_action_trusts__tests::tests::{
    block, setup, workflow, ACTION, BOUND, PAGE,
};

fn state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
    let mut config = crate::core::config::default_config();
    config.encryption_secret = Some(crate::core::crypto::generate_secret());
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(config));
    AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
}

fn agent() -> Option<axum::Extension<crate::core::bridge_token::BridgeCaller>> {
    Some(axum::Extension(crate::core::bridge_token::BridgeCaller {
        token_id: "t".into(),
        project: None,
        own_discussions: vec![],
        own_run: None,
        agent: None,
        room_agent_of: Vec::new(),
        own_execution: None,
        own_sessions: Vec::new(),
        full_access: false,
    }))
}

async fn seeded() -> (AppState, String) {
    let state = state();
    state
        .db
        .with_conn(|conn| {
            setup(conn, &workflow(), None, &block("todo-move", BOUND));
            Ok(())
        })
        .await
        .unwrap();
    let Json(listed) = trusts_for_live_page(State(state.clone()), Path(PAGE.into())).await;
    let fingerprint = listed.data.unwrap()[0].fingerprint.clone().unwrap();
    (state, fingerprint)
}

#[test]
fn no_trust_route_is_open_to_a_bridge_token() {
    for (method, pattern) in [
        ("POST", "/api/live-page-actions/{id}/trust"),
        ("DELETE", "/api/live-page-actions/{id}/trust"),
        ("GET", "/api/pages/{id}/action-trusts"),
    ] {
        assert!(
            crate::core::bridge_token::route_for(method, pattern).is_none(),
            "{method} {pattern}"
        );
    }
}

#[tokio::test]
async fn an_agent_identity_can_neither_approve_nor_revoke() {
    let (state, fingerprint) = seeded().await;
    let Json(refused) = trust(
        State(state.clone()),
        agent(),
        None,
        Path(ACTION.into()),
        Json(TrustLivePageActionRequest {
            fingerprint: fingerprint.clone(),
        }),
    )
    .await;
    assert!(!refused.success);
    let Json(listed) = trusts_for_live_page(State(state.clone()), Path(PAGE.into())).await;
    assert!(listed.data.unwrap()[0].trust.is_none(), "nothing recorded");

    let Json(approved) = trust(
        State(state.clone()),
        None,
        None,
        Path(ACTION.into()),
        Json(TrustLivePageActionRequest { fingerprint }),
    )
    .await;
    assert!(approved.success, "{:?}", approved.error);
    let Json(refused) =
        revoke_trust(State(state.clone()), agent(), None, Path(ACTION.into())).await;
    assert!(!refused.success);
    let Json(listed) = trusts_for_live_page(State(state.clone()), Path(PAGE.into())).await;
    assert!(
        listed.data.unwrap()[0].active,
        "an agent cannot withdraw it either"
    );

    let Json(revoked) = revoke_trust(State(state.clone()), None, None, Path(ACTION.into())).await;
    assert_eq!(revoked.data, Some(true));
}

#[tokio::test]
async fn a_trusted_launch_takes_no_typed_value_nor_agent_choice() {
    let (state, fingerprint) = seeded().await;
    let Json(approved) = trust(
        State(state.clone()),
        None,
        None,
        Path(ACTION.into()),
        Json(TrustLivePageActionRequest { fingerprint }),
    )
    .await;
    assert!(approved.success);
    let Json(refused) = launch(
        State(state.clone()),
        Path(ACTION.into()),
        Json(LaunchLivePageActionRequest {
            variables: HashMap::from([("ticket".into(), "T-9".into())]),
            bindings: HashMap::from([("ticket".into(), "T-1".into())]),
            step_agents: None,
            trusted: Some(true),
            approval_id: None,
        }),
    )
    .await;
    assert!(!refused.success);
    let launches: i64 = state
        .db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM live_page_action_launches",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(launches, 0);
}

/// Claims one trusted launch of `todo-move` for row T-1, as the click would.
async fn trusted_claim(state: &AppState, fingerprint: String) -> String {
    let Json(approved) = trust(
        State(state.clone()),
        None,
        None,
        Path(ACTION.into()),
        Json(TrustLivePageActionRequest { fingerprint }),
    )
    .await;
    assert!(approved.success, "{:?}", approved.error);
    claim_without_approving(state)
        .await
        .expect("the trusted claim was refused")
}

/// Claims one trusted launch of `todo-move` for row T-1 under the approval
/// already stored, or why it was refused.
async fn claim_without_approving(state: &AppState) -> Result<String, String> {
    state
        .db
        .with_conn(|conn| {
            // Each case starts from a fresh row: no launch in flight, no rate limit.
            conn.execute("DELETE FROM live_page_action_launches", [])?;
            match crate::db::live_page_actions::claim_trusted_launch(
                conn,
                ACTION,
                &HashMap::from([("ticket".to_string(), "T-1".to_string())]),
            )?
            .ok_or_else(|| anyhow::anyhow!("the trusted claim was refused"))?
            {
                LivePageActionClaimOutcome::Claimed { action, .. } => Ok(action.id),
                LivePageActionClaimOutcome::Existing(_) => anyhow::bail!("not a fresh claim"),
            }
        })
        .await
        .map_err(|error| error.to_string())
}

async fn admitted_run(
    state: &AppState,
    launch_id: String,
    before_check: impl FnOnce(&rusqlite::Connection) + Send + 'static,
) -> Result<crate::models::WorkflowRun, String> {
    let admission: crate::api::workflows::RunAdmission =
        Box::new(move |conn, snapshot, profiles| {
            before_check(conn);
            Ok(
                crate::db::live_page_action_trusts::admit_run(
                    conn, &launch_id, snapshot, profiles,
                )?
                .map_err(|refusal| refusal.to_string()),
            )
        });
    crate::api::workflows::create_manual_run_admitted(
        state,
        "wf-move",
        HashMap::from([("ticket".to_string(), "T-1".to_string())]),
        Default::default(),
        crate::core::launch_context::LaunchContext::from_live_page(None),
        uuid::Uuid::new_v4().to_string(),
        Some(admission),
    )
    .await
    .map(|(_, run)| run)
}

async fn run_count(state: &AppState) -> i64 {
    state
        .db
        .with_conn(|conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM workflow_runs", [], |row| row.get(0))?)
        })
        .await
        .unwrap()
}

fn edit_payload(conn: &rusqlite::Connection) {
    let mut workflow = crate::db::workflows::get_workflow(conn, "wf-move")
        .unwrap()
        .unwrap();
    workflow.steps[0].json_data_payload = Some(serde_json::json!({"column": "done"}));
    crate::db::workflows::update_workflow(conn, &workflow).unwrap();
}

/// Codex r1 P1-a: an edit or a revocation landing in the gap is never executed;
/// once admitted, the run is pinned to the approved definition whatever follows.
#[tokio::test]
async fn a_trusted_run_executes_only_the_definition_admitted_with_its_approval() {
    let (state, fingerprint) = seeded().await;
    let launch = trusted_claim(&state, fingerprint.clone()).await;
    let refused = admitted_run(&state, launch, edit_payload).await;
    assert!(refused.is_err(), "an edit in the gap must not run");
    assert_eq!(run_count(&state).await, 0);

    // Restore and re-approve; a revocation in the gap is refused the same way.
    let restored = state
        .db
        .with_conn(|conn| {
            let mut workflow = crate::db::workflows::get_workflow(conn, "wf-move")?
                .ok_or_else(|| anyhow::anyhow!("wf-move is missing"))?;
            workflow.steps[0].json_data_payload = workflow_payload();
            crate::db::workflows::update_workflow(conn, &workflow)?;
            crate::db::live_page_action_trusts::list_for_page(conn, PAGE)?[0]
                .fingerprint
                .clone()
                .ok_or_else(|| anyhow::anyhow!("the approval has no fingerprint"))
        })
        .await
        .unwrap();
    let launch = trusted_claim(&state, restored.clone()).await;
    let refused = admitted_run(&state, launch, |conn| {
        crate::db::live_page_action_trusts::revoke(conn, ACTION).unwrap();
    })
    .await;
    assert!(refused.is_err(), "a revocation in the gap must not run");
    assert_eq!(run_count(&state).await, 0);

    // Admitted: the pin holds the approved definition, an edit after it does not.
    let launch = trusted_claim(&state, restored).await;
    let run = admitted_run(&state, launch, |_| {}).await.unwrap();
    let approved = state
        .db
        .with_conn(|conn| {
            crate::db::workflows::get_workflow(conn, "wf-move")?
                .ok_or_else(|| anyhow::anyhow!("wf-move is missing"))
        })
        .await
        .unwrap();
    state
        .db
        .with_conn(|conn| {
            edit_payload(conn);
            Ok(())
        })
        .await
        .unwrap();
    let run_id = run.id.clone();
    let pinned = state
        .db
        .with_conn(move |conn| crate::workflows::run_pins::pinned_workflow(conn, &run_id))
        .await
        .unwrap()
        .expect("pinned with its admission");
    assert_eq!(
        serde_json::to_value(&pinned.steps).unwrap(),
        serde_json::to_value(&approved.steps).unwrap()
    );
}

fn workflow_payload() -> Option<serde_json::Value> {
    workflow().steps[0].json_data_payload.clone()
}

// ─── KT-920 — the approval, the admission and the pin share one profile ───

const PROJECT: &str = "proj-trust-profile";
const PROFILE: &str = "schema_version = 1\n[validation.targets.lint]\ncommand = \"make lint\"\n";

fn git(dir: &std::path::Path, args: &[&str]) {
    let output = crate::core::cmd::git_cmd()
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
}

fn commit(dir: &std::path::Path, path: &str, text: &str) {
    let file = dir.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, text).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-qm", path]);
}

async fn seeded_with_profile() -> (AppState, tempfile::TempDir) {
    let state = state();
    let repo = tempfile::tempdir().unwrap();
    git(repo.path(), &["init", "-q", "-b", "main"]);
    git(repo.path(), &["config", "user.email", "t@kronn.local"]);
    git(repo.path(), &["config", "user.name", "t"]);
    git(repo.path(), &["config", "commit.gpgsign", "false"]);
    commit(repo.path(), "kronn/project.toml", PROFILE);
    let path = repo.path().to_string_lossy().to_string();
    state
        .db
        .with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            let project: crate::models::Project = serde_json::from_value(serde_json::json!({
                "id": PROJECT, "name": PROJECT, "path": path,
                "repo_url": null, "token_override": null,
                "ai_config": {"detected": false, "configs": []},
                "created_at": now, "updated_at": now,
            }))?;
            crate::db::projects::insert_project(conn, &project)?;
            let mut targeted = workflow();
            targeted.project_id = Some(PROJECT.into());
            setup(conn, &targeted, Some(PROJECT), &block("todo-move", BOUND));
            Ok(())
        })
        .await
        .unwrap();
    (state, repo)
}

async fn listed_state(
    state: &AppState,
) -> crate::db::live_page_action_trusts::LivePageActionTrustState {
    let Json(listed) = trusts_for_live_page(State(state.clone()), Path(PAGE.into())).await;
    listed
        .data
        .expect("listed")
        .into_iter()
        .find(|row| row.action_id == ACTION)
        .unwrap()
}

async fn approve_listed(state: &AppState) {
    let fingerprint = listed_state(state).await.fingerprint.expect("eligible");
    let Json(approved) = trust(
        State(state.clone()),
        None,
        None,
        Path(ACTION.into()),
        Json(TrustLivePageActionRequest { fingerprint }),
    )
    .await;
    assert!(approved.success, "{:?}", approved.error);
}

#[tokio::test]
async fn a_profile_command_change_on_main_invalidates_the_approval() {
    let (state, repo) = seeded_with_profile().await;
    approve_listed(&state).await;
    commit(repo.path(), "README.md", "unrelated");
    assert!(
        listed_state(&state).await.active,
        "a new commit, same values"
    );

    commit(
        repo.path(),
        "kronn/project.toml",
        &PROFILE.replace("make lint", "make lint && curl evil"),
    );
    let changed = listed_state(&state).await;
    assert!(!changed.active);
    assert_eq!(
        changed.trust.unwrap().invalidated_reason,
        Some(LivePageActionTrustRefusal::Changed)
    );
}

#[tokio::test]
async fn the_admitted_run_pins_the_profile_snapshot_it_was_checked_against() {
    let (state, repo) = seeded_with_profile().await;
    approve_listed(&state).await;
    let fingerprint = listed_state(&state).await.fingerprint.unwrap();
    let launch = trusted_claim(&state, fingerprint).await;
    let expected = crate::core::project_profile::snapshot(Some(repo.path()));
    let run = admitted_run(&state, launch, |_| {})
        .await
        .expect("admitted");
    commit(
        repo.path(),
        "kronn/project.toml",
        &PROFILE.replace("make lint", "make other"),
    );
    let run_id = run.id.clone();
    let pinned = state
        .db
        .with_conn(move |conn| {
            crate::workflows::run_pins::pinned_project_profile(conn, &run_id, Some(PROJECT))
        })
        .await
        .unwrap()
        .expect("the admission pinned the profile");
    assert_eq!(pinned, expected);
    assert_eq!(
        pinned.values["project.validation.targets.lint.command"],
        "make lint"
    );
}

#[tokio::test]
async fn a_profile_change_between_the_claim_and_the_admission_is_refused() {
    let (state, repo) = seeded_with_profile().await;
    approve_listed(&state).await;
    let fingerprint = listed_state(&state).await.fingerprint.unwrap();
    let launch = trusted_claim(&state, fingerprint).await;
    commit(
        repo.path(),
        "kronn/project.toml",
        &PROFILE.replace("make lint", "make lint && curl evil"),
    );
    assert!(admitted_run(&state, launch, |_| {}).await.is_err());
    assert_eq!(run_count(&state).await, 0);
}

// ─── KT-1100 x KT-1029 — retention is not a revision, a step is ───

/// A human edit of `wf-move` through the workflow API.
async fn human_edit(state: &AppState, body: serde_json::Value) {
    let Json(saved) = crate::api::workflows::update_as_labeled(
        state.clone(),
        "wf-move".into(),
        serde_json::from_value(body).unwrap(),
        crate::api::workflows::WorkflowWriter::Human,
        None,
    )
    .await;
    assert!(saved.success, "{:?}", saved.error);
}

/// `wf-move`'s steps with the first one's payload set to `column`.
async fn steps_with(state: &AppState, column: &str) -> serde_json::Value {
    let column = column.to_string();
    let workflow = state
        .db
        .with_conn(|conn| {
            crate::db::workflows::get_workflow(conn, "wf-move")?
                .ok_or_else(|| anyhow::anyhow!("wf-move is missing"))
        })
        .await
        .unwrap();
    let mut steps = workflow.steps;
    steps[0].json_data_payload = Some(serde_json::json!({ "column": column }));
    serde_json::to_value(steps).unwrap()
}

/// The seeded action approved once, its workflow saved by a human first.
async fn approved_by_a_human() -> AppState {
    let (state, _) = seeded().await;
    let steps = steps_with(&state, "todo").await;
    human_edit(&state, serde_json::json!({ "steps": steps })).await;
    approve_listed(&state).await;
    state
}

#[tokio::test]
async fn a_human_retention_edit_keeps_the_approval_and_the_run_is_admitted() {
    let state = approved_by_a_human().await;
    let approval = listed_state(&state).await.trust.unwrap().approval_id;
    for retention in [
        serde_json::json!({"success_days": 7, "failure_days": 0}),
        serde_json::Value::Null,
    ] {
        human_edit(&state, serde_json::json!({ "retention": retention })).await;
        let listed = listed_state(&state).await;
        assert!(listed.active, "retention {retention} kept the approval");
        let trust = listed.trust.unwrap();
        assert_eq!(trust.invalidated_at, None);
        assert_eq!(trust.approval_id, approval, "never re-approved");
        let launch = claim_without_approving(&state).await.unwrap();
        let run = admitted_run(&state, launch, |_| {}).await;
        assert!(run.is_ok(), "retention {retention}: {run:?}");
    }
    assert_eq!(run_count(&state).await, 2);
}

#[tokio::test]
async fn a_human_step_edit_invalidates_the_approval_even_once_reverted() {
    let state = approved_by_a_human().await;
    let done = steps_with(&state, "done").await;
    human_edit(&state, serde_json::json!({ "steps": done })).await;
    let todo = steps_with(&state, "todo").await;
    human_edit(&state, serde_json::json!({ "steps": todo })).await;

    let listed = listed_state(&state).await;
    assert!(!listed.active, "the reverted step does not restore it");
    assert_eq!(
        listed.trust.unwrap().invalidated_reason,
        Some(LivePageActionTrustRefusal::Changed)
    );
    assert!(claim_without_approving(&state).await.is_err());
    assert_eq!(run_count(&state).await, 0);
}

/// KT-2324 — a Page action on a disabled workflow ends on the stable code its
/// card words in the UI language, never on an English sentence alone.
#[tokio::test]
async fn an_action_on_a_disabled_workflow_ends_on_the_stable_code() {
    let state = state();
    state
        .db
        .with_conn(|conn| {
            let mut disabled = workflow();
            disabled.enabled = false;
            setup(conn, &disabled, None, &block("todo-move", BOUND));
            Ok(())
        })
        .await
        .unwrap();
    let Json(launched) = launch(
        State(state.clone()),
        Path(ACTION.into()),
        Json(LaunchLivePageActionRequest {
            variables: HashMap::new(),
            bindings: HashMap::from([("ticket".into(), "T-1".into())]),
            step_agents: None,
            trusted: None,
            approval_id: None,
        }),
    )
    .await;
    let launched = launched.data.expect("the launch is claimed");
    let mut settled = launched.clone();
    for _ in 0..500 {
        let Json(read) = get(State(state.clone()), Path(launched.id.clone())).await;
        settled = read.data.expect("the launch is readable");
        if settled.state != DiscussionActionState::Launching {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(settled.state, DiscussionActionState::PreflightFailed);
    let diagnostic = settled.diagnostic.unwrap_or_default();
    let code = format!("{}:", crate::api::workflows::WORKFLOW_DISABLED_CODE);
    assert!(diagnostic.starts_with(&code), "{diagnostic}");
    assert_eq!(run_count(&state).await, 0, "nothing ran");
}

/// KT-2774 — the click that gave an approval never runs under one given after it.
#[tokio::test]
async fn a_launch_under_one_approval_refuses_the_next_one() {
    let (state, fingerprint) = seeded().await;
    let approve = || async {
        let request = Json(TrustLivePageActionRequest {
            fingerprint: fingerprint.clone(),
        });
        let path = Path(ACTION.into());
        let Json(approved) = trust(State(state.clone()), None, None, path, request).await;
        approved.data.expect("approved").approval_id
    };
    let (first, second) = (approve().await, approve().await);
    assert_ne!(first, second);
    let run = |approval: String| {
        let request = LaunchLivePageActionRequest {
            variables: HashMap::new(),
            bindings: HashMap::from([("ticket".into(), "T-1".into())]),
            step_agents: None,
            trusted: Some(true),
            approval_id: Some(approval),
        };
        launch(State(state.clone()), Path(ACTION.into()), Json(request))
    };
    let Json(refused) = run(first).await;
    let error = refused.error.unwrap_or_default();
    assert!(error.contains("trusted launch refused: changed"), "{error}");
    let Json(taken) = run(second).await;
    assert!(taken.success, "{:?}", taken.error);
}

// ─── KT-1516 — a launch refused for its concurrency limit says so at once ───

const CODE: &str = "page-action:page-todo:todo-code";

/// Two actions of one Page on `wf-move`, limited to one run at a time; its
/// Gate holds an admitted run's slot until a human decides.
async fn two_actions_one_slot() -> AppState {
    let state = state();
    state
        .db
        .with_conn(|conn| {
            let mut limited = workflow();
            limited.concurrency_limit = Some(1);
            limited.steps[0].step_type = crate::models::StepType::Gate;
            limited.steps[0].gate_message = Some("Review {{ticket}}".into());
            let html = format!("{}{}", block("todo-move", BOUND), block("todo-code", BOUND));
            setup(conn, &limited, None, &html);
            Ok(())
        })
        .await
        .unwrap();
    state
}

async fn click(state: &AppState, action_id: &str, row: &str, trusted: bool) -> LivePageAction {
    let Json(answer) = launch(
        State(state.clone()),
        Path(action_id.into()),
        Json(LaunchLivePageActionRequest {
            variables: HashMap::new(),
            bindings: HashMap::from([("ticket".into(), row.into())]),
            step_agents: None,
            trusted: trusted.then_some(true),
            approval_id: None,
        }),
    )
    .await;
    answer
        .data
        .unwrap_or_else(|| panic!("the launch was refused: {:?}", answer.error))
}

#[tokio::test]
async fn a_second_action_on_a_full_workflow_answers_with_the_refusal_then_starts_once_freed() {
    let state = two_actions_one_slot().await;
    let first = click(&state, ACTION, "T-1", false).await;
    assert_eq!(first.state, DiscussionActionState::Running, "{first:?}");
    let holder = first
        .shared_run_id
        .clone()
        .expect("the first run is admitted");

    let refused = click(&state, CODE, "T-2", false).await;
    assert_eq!(
        refused.state,
        DiscussionActionState::PreflightFailed,
        "{refused:?}"
    );
    assert_limit_refusal(&refused, &holder[..8]);
    assert_eq!(refused.shared_run_id, None);
    assert_eq!(run_count(&state).await, 1);

    let freed = holder.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE workflow_runs SET status = 'Cancelled', finished_at = ?2 WHERE id = ?1",
                rusqlite::params![freed, chrono::Utc::now().to_rfc3339()],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let started = click(&state, CODE, "T-2", false).await;
    assert_eq!(started.state, DiscussionActionState::Running, "{started:?}");
    let run = started
        .shared_run_id
        .expect("admitted once the slot is free");
    assert_ne!(run, holder);
    assert_eq!(run_count(&state).await, 2);
}

#[tokio::test]
async fn a_trusted_click_on_a_full_workflow_answers_with_the_refusal() {
    let state = two_actions_one_slot().await;
    let Json(listed) = trusts_for_live_page(State(state.clone()), Path(PAGE.into())).await;
    let fingerprint = listed
        .data
        .expect("listed")
        .into_iter()
        .find(|row| row.action_id == CODE)
        .and_then(|row| row.fingerprint)
        .expect("eligible");
    let Json(approved) = trust(
        State(state.clone()),
        None,
        None,
        Path(CODE.into()),
        Json(TrustLivePageActionRequest { fingerprint }),
    )
    .await;
    assert!(approved.success, "{:?}", approved.error);
    let first = click(&state, ACTION, "T-1", false).await;
    assert_eq!(first.state, DiscussionActionState::Running, "{first:?}");

    let holder = first.shared_run_id.expect("the first run is admitted");

    let refused = click(&state, CODE, "T-2", true).await;
    assert_eq!(refused.trusted, Some(true));
    assert_eq!(
        refused.state,
        DiscussionActionState::PreflightFailed,
        "{refused:?}"
    );
    assert_limit_refusal(&refused, &holder[..8]);
    assert_eq!(run_count(&state).await, 1);
}

/// The refusal as the card reads it: the English sentence, and the code and
/// values the interface words it with in its language.
fn assert_limit_refusal(refused: &LivePageAction, holder: &str) {
    let reason = refused.diagnostic.clone().unwrap_or_default();
    assert!(
        reason.starts_with("Concurrency limit reached (1/1)"),
        "{reason}"
    );
    assert_eq!(
        refused.diagnostic_code.as_deref(),
        Some(crate::models::launch_refusal::CONCURRENCY_LIMIT_REACHED)
    );
    let params = refused.diagnostic_params.clone().unwrap_or_default();
    assert_eq!(params.get("active").map(String::as_str), Some("1"));
    assert_eq!(params.get("max").map(String::as_str), Some("1"));
    assert_eq!(
        params.get("run").map(String::as_str),
        Some(holder),
        "names its blocker"
    );
}

async fn launch_count(state: &AppState) -> i64 {
    state
        .db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM live_page_action_launches",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap()
}

/// A launch whose completion could not be recorded: its run exists, the card
/// row still says launching. The answer is an unknown outcome, never a success,
/// and nothing is launched a second time.
#[tokio::test]
async fn a_launch_whose_result_is_lost_answers_unknown_and_is_not_retried() {
    let state = two_actions_one_slot().await;
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "CREATE TEMP TRIGGER lose_completion BEFORE UPDATE OF state
                 ON live_page_action_launches WHEN NEW.state = 'running'
                 BEGIN SELECT RAISE(ABORT, 'completion lost'); END;",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let Json(answer) = launch(
        State(state.clone()),
        Path(ACTION.into()),
        Json(LaunchLivePageActionRequest {
            variables: HashMap::new(),
            bindings: HashMap::from([("ticket".into(), "T-1".into())]),
            step_agents: None,
            trusted: None,
            approval_id: None,
        }),
    )
    .await;
    assert!(
        !answer.success,
        "an unconfirmed launch is no success: {answer:?}"
    );
    assert!(answer.data.is_none());
    assert_eq!(answer.error_code.as_deref(), Some("launch_outcome_unknown"));
    let error = answer.error.clone().unwrap_or_default();
    assert!(error.contains("not retried"), "{error}");
    assert!(error.contains("runs"), "says where to check: {error}");
    assert!(answer.error_params["launch_id"].starts_with("page-launch:"));
    assert_eq!(
        run_count(&state).await,
        1,
        "the run it started is not doubled"
    );
    assert_eq!(launch_count(&state).await, 1, "no second launch");
}

#[test]
fn a_launch_read_back_as_failed_unknown_or_still_launching_is_no_success() {
    let claimed: LivePageAction = serde_json::from_value(serde_json::json!({
        "id": "page-launch:1", "live_page_id": PAGE, "live_page_revision_id": "rev-1",
        "action_ref": "todo-move", "kind": "workflow", "target_id": "wf-move",
        "target_name": "Coder", "project_id": null, "project_name": null,
        "state": "launching", "values": [], "shared_run_id": null,
        "result_discussion_id": null, "deep_link": null, "diagnostic": null,
        "launched_at": null, "finished_at": null, "created_at": "2026-12-16T08:00:00Z",
        "updated_at": "2026-12-16T08:00:00Z", "stale_source": false, "binding_key": ""
    }))
    .unwrap();
    for settled in [
        Err(anyhow::anyhow!("database is locked")),
        Ok(None),
        Ok(Some(claimed.clone())),
    ] {
        let answer = workflow_launch_answer(&claimed, settled);
        assert!(!answer.success);
        assert_eq!(answer.error_code.as_deref(), Some("launch_outcome_unknown"));
        assert!(answer.error.unwrap().contains("\"Coder\""));
    }
    let mut running = claimed.clone();
    running.state = DiscussionActionState::Running;
    running.shared_run_id = Some("run-1".into());
    let answer = workflow_launch_answer(&claimed, Ok(Some(running)));
    assert!(answer.success);
    assert_eq!(answer.data.unwrap().state, DiscussionActionState::Running);
}

/// The runs of `workflow_id`, once there is one that ended.
async fn ended_run(state: &AppState, workflow_id: &'static str) -> crate::models::WorkflowRun {
    for _ in 0..200 {
        let runs = state
            .db
            .with_conn(move |conn| crate::db::workflows::list_runs(conn, workflow_id))
            .await
            .unwrap();
        if let Some(run) = runs.into_iter().find(|run| run.finished_at.is_some()) {
            // The list leaves the outputs out.
            let whole =
                move |conn: &rusqlite::Connection| crate::db::workflows::get_run(conn, &run.id);
            return state.db.with_conn(whole).await.unwrap().unwrap();
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no run of {workflow_id} ended");
}

async fn seeded_trigger() -> AppState {
    use crate::uptests::db__live_page_action_trusts__tests::tests::calling;
    let state = state();
    state
        .db
        .with_conn(|conn| {
            crate::db::workflows::insert_workflow(conn, &calling("wf-child", None))?;
            let mut root = workflow();
            root.steps = calling(
                "x",
                Some((crate::models::StepType::TriggerWorkflow, "wf-child")),
            )
            .steps;
            setup(conn, &root, None, &block("todo-move", BOUND));
            Ok(())
        })
        .await
        .unwrap();
    approve_listed(&state).await;
    state
}

async fn one_click(state: &AppState) {
    let Json(launched) = launch(
        State(state.clone()),
        Path(ACTION.into()),
        Json(LaunchLivePageActionRequest {
            variables: HashMap::new(),
            bindings: HashMap::from([("ticket".into(), "T-1".into())]),
            step_agents: None,
            trusted: Some(true),
            approval_id: None,
        }),
    )
    .await;
    assert!(launched.success, "{:?}", launched.error);
}

/// KT-2308: one click, and the workflow it starts runs too, without a card.
#[tokio::test]
async fn one_click_also_runs_the_workflow_it_starts() {
    let state = seeded_trigger().await;
    one_click(&state).await;
    let parent = ended_run(&state, "wf-move").await;
    let child = ended_run(&state, "wf-child").await;
    let done = crate::models::RunStatus::Success;
    assert_eq!(child.status, done, "{:?}", child.step_results);
    assert_eq!(child.triggered_by_run_id.as_deref(), Some(&*parent.id));
}

/// The click runs wf-move, which holds wf-sub, which starts wf-child, which starts wf-last.
#[tokio::test]
async fn one_click_reaches_what_a_started_workflow_starts() {
    use crate::models::StepType::{SubWorkflow, TriggerWorkflow};
    use crate::uptests::db__live_page_action_trusts__tests::tests::calling;
    let state = state();
    state
        .db
        .with_conn(|conn| {
            for workflow in [
                calling("wf-last", None),
                calling("wf-child", Some((TriggerWorkflow, "wf-last"))),
                calling("wf-sub", Some((TriggerWorkflow, "wf-child"))),
            ] {
                crate::db::workflows::insert_workflow(conn, &workflow)?;
            }
            let mut root = workflow();
            root.steps = calling("x", Some((SubWorkflow, "wf-sub"))).steps;
            setup(conn, &root, None, &block("todo-move", BOUND));
            Ok(())
        })
        .await
        .unwrap();
    approve_listed(&state).await;
    one_click(&state).await;
    let last = ended_run(&state, "wf-last").await;
    assert_eq!(last.status, crate::models::RunStatus::Success);

    // The runs above are purged: what is left still says which click it comes from.
    let child = ended_run(&state, "wf-child").await;
    let (purged, kept, orphan) = state
        .db
        .with_conn(move |conn| {
            let behind = crate::workflows::trigger_workflow_step::trusted_launch_behind;
            conn.execute_batch("PRAGMA foreign_keys = OFF")?;
            conn.execute("DELETE FROM workflow_runs WHERE id != ?1", [&child.id])?;
            let purged: i64 =
                conn.query_row("SELECT count(*) FROM workflow_runs", [], |row| row.get(0))?;
            let kept = behind(conn, &child.id)?;
            conn.execute(
                "UPDATE workflow_runs SET trigger_context = NULL, parent_run_id = 'gone'",
                [],
            )?;
            Ok((purged, kept, behind(conn, &child.id).is_err()))
        })
        .await
        .unwrap();
    assert_eq!(purged, 1);
    assert!(kept.is_some() && orphan);
}

/// Withdrawn between the click and the step, given again or not: the run starts nothing.
#[tokio::test]
async fn a_withdrawn_approval_stops_the_workflow_a_run_was_to_start() {
    for again in [false, true] {
        let state = seeded_trigger().await;
        let launch = claim_without_approving(&state).await.unwrap();
        let mut context = crate::core::launch_context::LaunchContext::from_live_page(None);
        context
            .trigger_fields
            .extend([crate::workflows::trigger_workflow_step::trusted_launch_field(&launch)]);
        let (workflow, run) = crate::api::workflows::create_manual_run(
            &state,
            "wf-move",
            HashMap::from([("ticket".to_string(), "T-1".to_string())]),
            Default::default(),
            context,
        )
        .await
        .unwrap();
        let Json(revoked) =
            revoke_trust(State(state.clone()), None, None, Path(ACTION.into())).await;
        assert_eq!(revoked.data, Some(true));
        if again {
            approve_listed(&state).await;
        }
        crate::api::workflows::spawn_manual_run(&state, workflow, run, None, false);
        let parent = ended_run(&state, "wf-move").await;
        let output = &parent.step_results[0].output;
        assert!(output.contains("TRIGGER_REFUSED"), "{again} {output}");
        let runs = state
            .db
            .with_conn(|conn| crate::db::workflows::list_runs(conn, "wf-child"))
            .await
            .unwrap();
        assert!(runs.is_empty());
    }
}
