//! KT-2323 — a launch whose agent cannot start is refused before anything is
//! created: a workflow run, or a Quick Prompt's discussions. The interface reads
//! a code; an agent reads an English sentence that says how to fix it.

use super::*;
use crate::workflows::run_preflight::{UnavailableAgent, AGENTS_UNAVAILABLE};

const KIRO_TURNED_OFF: &str = "Workflow not launched, no run was created: step 2 needs Kiro, \
     which is turned off. Install or enable the agent in Settings › Agents and models, or \
     choose another one.";

/// Kiro turned off in Settings: not launchable whatever the host has installed.
fn state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
    let mut config = crate::core::config::default_config();
    config.encryption_secret = Some(crate::core::crypto::generate_secret());
    config.disabled_agents = vec![AgentType::Kiro];
    // A declared LiteLLM proxy needs no local binary: launchable anywhere.
    config.agents.lite_llm.base_url = Some("http://127.0.0.1:9".into());
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(config));
    AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
}

async fn count(state: &AppState, table: &'static str) -> i64 {
    state
        .db
        .with_conn(move |conn| {
            Ok(
                conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })?,
            )
        })
        .await
        .unwrap()
}

/// A workflow in a project of its own (no test route serves it), whose second
/// step runs on `agent`.
async fn saved_workflow(state: &AppState, project: &std::path::Path, agent: &str) -> Workflow {
    let path = project.to_string_lossy().into_owned();
    state
        .db
        .with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('proj-launch', 'Launch', ?1, ?2, ?2)",
                rusqlite::params![path, now],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let request: CreateWorkflowRequest = serde_json::from_value(serde_json::json!({
        "name": "launch", "project_id": "proj-launch", "trigger": {"type": "Manual"},
        "steps": [
            {"name": "step-1", "step_type": {"type": "JsonData"}, "json_data_payload": {"n": 1}},
            {"name": "step-2", "step_type": {"type": "Agent"}, "agent": agent,
             "prompt_template": "Say hello"},
        ],
    }))
    .unwrap();
    let Json(created) = create_as(state.clone(), request, WorkflowWriter::Human).await;
    created.data.expect("an unavailable agent is saved")
}

#[tokio::test]
async fn a_launch_whose_agent_is_not_enabled_records_no_run_and_says_why() {
    let state = state();
    let project = tempfile::TempDir::new().unwrap();
    let workflow = saved_workflow(&state, project.path(), "Kiro").await;

    // The interface's trigger reads the code and the steps.
    let coded = create_manual_run_coded(
        &state,
        &workflow.id,
        Default::default(),
        Default::default(),
        Default::default(),
        Uuid::new_v4().to_string(),
        None,
    )
    .await
    .expect_err("the launch is refused");
    let (code, list) = coded.split_once(':').expect("a code, then the steps");
    assert_eq!(code, AGENTS_UNAVAILABLE, "{coded}");
    assert_eq!(
        serde_json::from_str::<Vec<UnavailableAgent>>(list).unwrap(),
        vec![UnavailableAgent {
            step: "step-2".into(),
            position: 2,
            agent: AgentType::Kiro,
            reviewer: false,
            sub_workflow: None,
            turned_off: true,
            native_setup: None,
        }]
    );

    // A launcher that stores no code (a TriggerWorkflow step) gets the sentence.
    let readable = create_manual_run(
        &state,
        &workflow.id,
        Default::default(),
        Default::default(),
        Default::default(),
    )
    .await
    .expect_err("the launch is refused");
    assert_eq!(readable, KIRO_TURNED_OFF);

    // MCP: the sentence for the agent, the code and the agents beside it.
    let Json(answer) = crate::api::mcp_remote::workflow_trigger(
        State(state.clone()),
        None,
        Json(serde_json::from_value(serde_json::json!({"workflow_id": workflow.id})).unwrap()),
    )
    .await;
    assert_eq!(answer.error.as_deref(), Some(KIRO_TURNED_OFF));
    assert_eq!(answer.error_code.as_deref(), Some(AGENTS_UNAVAILABLE));
    assert_eq!(
        answer.error_params.get("agents").map(String::as_str),
        Some("Kiro")
    );
    assert_eq!(count(&state, "workflow_runs").await, 0, "no run row");
}

#[tokio::test]
async fn a_cli_workflow_launch_records_the_session_outside_the_trigger_context() {
    let state = state();
    let project = tempfile::TempDir::new().unwrap();
    let workflow = saved_workflow(&state, project.path(), "LiteLlm").await;
    let seat = state
        .db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id,title,created_at,updated_at)
                      VALUES ('d','Fixture','now','now')",
                [],
            )?;
            crate::db::discussion_sessions::join_disc_session_resumable(
                conn, "d", "Codex", "session",
            )
        })
        .await
        .unwrap();
    create_manual_run(
        &state,
        &workflow.id,
        Default::default(),
        Default::default(),
        crate::core::launch_context::LaunchContext {
            launch_cli_session_id: Some(seat.session_pk),
            ..Default::default()
        },
    )
    .await
    .expect("admitted");
    let (owner, trigger) = state
        .db
        .with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT launch_cli_session_id, trigger_context FROM workflow_runs",
                [],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?)),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(owner, seat.session_pk);
    assert!(!trigger.unwrap_or_default().contains("kr-resume-"));
}

#[tokio::test]
async fn a_launch_whose_agents_can_start_records_its_run() {
    let state = state();
    let project = tempfile::TempDir::new().unwrap();
    let workflow = saved_workflow(&state, project.path(), "LiteLlm").await;

    create_manual_run(
        &state,
        &workflow.id,
        Default::default(),
        Default::default(),
        Default::default(),
    )
    .await
    .expect("admitted");
    assert_eq!(count(&state, "workflow_runs").await, 1);
}

async fn saved_quick_prompt(state: &AppState, id: &str, agent: &str, connection: Option<&str>) {
    let quick_prompt: crate::models::QuickPrompt = serde_json::from_value(serde_json::json!({
        "id": id, "name": "Triage", "icon": "Q", "description": "",
        "prompt_template": "Triage {{ticket}}", "project_id": null,
        "variables": [{"name": "ticket", "label": "Ticket", "placeholder": ""}],
        "agent": agent, "connection_id": connection,
        "created_at": "2026-12-10T00:00:00Z", "updated_at": "2026-12-10T00:00:00Z"
    }))
    .unwrap();
    state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::insert_quick_prompt(conn, &quick_prompt))
        .await
        .unwrap();
}

const QP_KIRO_TURNED_OFF: &str = "Quick Prompt 'Triage' not launched, no discussion was \
     created: Kiro is turned off, not installed, not allowed to start in Kronn. \
     Install or enable the agent in Settings › Agents and \
     models, or choose another one.";

fn refused_for<T: serde::Serialize>(answer: &ApiResponse<T>, agents: &str) {
    assert!(!answer.success);
    assert_eq!(answer.error_code.as_deref(), Some(AGENTS_UNAVAILABLE));
    assert_eq!(
        answer.error_params.get("agents").map(String::as_str),
        Some(agents)
    );
}

#[tokio::test]
async fn a_refused_quick_prompt_creates_no_discussion_and_returns_the_code() {
    use crate::api::{mcp_remote, quick_prompts};
    let state = state();
    saved_quick_prompt(&state, "qp-kiro", "Kiro", None).await;
    let vars = serde_json::json!({"ticket": "EW-1"});

    let Json(single) = mcp_remote::qp_run(
        State(state.clone()),
        None,
        Json(
            serde_json::from_value(serde_json::json!({"qp_id": "qp-kiro", "vars": vars})).unwrap(),
        ),
    )
    .await;
    refused_for(&single, "Kiro");
    assert_eq!(single.error.as_deref(), Some(QP_KIRO_TURNED_OFF));

    // An agent override is the agent that would run.
    let Json(overridden) = mcp_remote::qp_run(
        State(state.clone()),
        None,
        Json(
            serde_json::from_value(serde_json::json!({
                "qp_id": "qp-kiro", "vars": vars, "agent": "LiteLlm"
            }))
            .unwrap(),
        ),
    )
    .await;
    assert_ne!(
        overridden.error_code.as_deref(),
        Some(AGENTS_UNAVAILABLE),
        "{:?}",
        overridden.error
    );
    let launched = count(&state, "discussions").await;

    let Json(batch) = mcp_remote::qp_batch_run(
        State(state.clone()),
        None,
        Json(
            serde_json::from_value(serde_json::json!({
                "qp_id": "qp-kiro", "items": [{"vars": vars}]
            }))
            .unwrap(),
        ),
    )
    .await;
    refused_for(&batch, "Kiro");

    let Json(http_batch) = quick_prompts::batch_run(
        State(state.clone()),
        Path("qp-kiro".into()),
        Json(
            serde_json::from_value(serde_json::json!({
                "batch_name": "b", "items": [{"title": "EW-1", "variables": vars}]
            }))
            .unwrap(),
        ),
    )
    .await;
    refused_for(&http_batch, "Kiro");

    // A comparison names only the agents that cannot start.
    let Json(compare) = quick_prompts::compare_agents(
        State(state.clone()),
        Path("qp-kiro".into()),
        Json(
            serde_json::from_value(serde_json::json!({
                "prompt": "Triage EW-1", "batch_name": "c", "variables": vars,
                "targets": [{"agent": "LiteLlm", "tier": "default"},
                            {"agent": "Kiro", "tier": "default"}]
            }))
            .unwrap(),
        ),
    )
    .await;
    refused_for(&compare, "Kiro");

    assert_eq!(
        count(&state, "discussions").await,
        launched,
        "no refused launch created a discussion"
    );
}

#[tokio::test]
async fn a_quick_prompt_on_a_connection_is_left_to_its_connection() {
    let state = state();
    // No proxy URL and no binary needed: a LiteLLM step on a named connection.
    state.config.write().await.agents.lite_llm.base_url = None;
    let refused = crate::workflows::run_preflight::quick_prompt_launch_refusal::<()>(
        &state,
        "Triage",
        &[(AgentType::LiteLlm, Some("conn-litellm"))],
    )
    .await;
    assert!(
        refused.is_none(),
        "a connection is judged by its own checks"
    );
    let refused = crate::workflows::run_preflight::quick_prompt_launch_refusal::<()>(
        &state,
        "Triage",
        &[(AgentType::Custom, Some("conn-custom"))],
    )
    .await;
    assert!(refused.is_none());
}

// KT-2451 (Claude 6) — a native step agent below the workflow's Accès complet
// is refused before the run exists, in the interface's language.
#[tokio::test]
#[serial_test::serial]
async fn a_native_step_below_full_access_records_no_run_and_says_why() {
    let state = state();
    state.declare_installed(&[AgentType::GeminiCli]);
    state.config.write().await.ui_language = "fr".into();
    let _on = crate::core::config::test_native_enabled::set(&AgentType::GeminiCli, true);
    let project = tempfile::TempDir::new().unwrap();
    let workflow = saved_workflow(&state, project.path(), "GeminiCli").await;
    let refused = create_manual_run(
        &state,
        &workflow.id,
        Default::default(),
        Default::default(),
        Default::default(),
    )
    .await
    .expect_err("refused below Full access");
    assert!(
        refused.contains("Gemini CLI") && refused.contains("Accès complet"),
        "{refused}"
    );
    assert!(refused.contains("native_full_level_required"), "{refused}");
    assert_eq!(count(&state, "workflow_runs").await, 0, "no run row");
}

/// Everything « Test » on `step` streams, once its run ends.
async fn step_test_events(state: &AppState, step: WorkflowStep) -> String {
    step_test_events_in(state, step, None).await
}

/// [`step_test_events`] of a step saved in `workflow_id`.
async fn step_test_events_in(
    state: &AppState,
    step: WorkflowStep,
    workflow_id: Option<&str>,
) -> String {
    use axum::response::IntoResponse;
    let request = TestStepRequest {
        step,
        project_id: None,
        workflow_id: workflow_id.map(str::to_owned),
        mock_previous_output: None,
        mock_variables: None,
        variables: vec![],
        dry_run: true,
    };
    let response = test_step(State(state.clone()), Json(request)).await;
    let bytes = axum::body::to_bytes(response.into_response().into_body(), usize::MAX)
        .await
        .unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn agent_step(agent: AgentType) -> WorkflowStep {
    WorkflowStep {
        name: "tested".into(),
        step_type: StepType::Agent,
        agent,
        prompt_template: "Say hello".into(),
        ..WorkflowStep::default()
    }
}

// KT-2451 — « Test » launches at the level, never at the saved switch (which
// enabling a native agent sets): an enabled native agent at Standard is refused,
// and nothing starts.
#[tokio::test]
#[serial_test::serial]
async fn a_step_test_of_a_native_agent_below_full_access_starts_nothing() {
    let state = state();
    state.declare_installed(&[AgentType::GeminiCli]);
    state.config.write().await.agents.gemini_cli.full_access = true;
    let _on = crate::core::config::test_native_enabled::set(&AgentType::GeminiCli, true);
    let capture = crate::acp::test_native_spawn::capture();
    let events = step_test_events(&state, agent_step(AgentType::GeminiCli)).await;
    let spawns = crate::acp::test_native_spawn::spawns();
    drop(capture);
    assert!(spawns.is_empty(), "started: {spawns:?}");
    assert!(events.contains("native_full_level_required"), "{events}");
}

// KT-2451 — the same for Claude Code: a level lowered after its switch was saved
// (the Access page never rewrites config.toml) launches it confined.
#[cfg(unix)] // the stand-in claude is a /bin/sh script made executable
#[tokio::test]
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_step_test_of_claude_below_full_access_launches_it_confined() {
    if crate::core::env::is_docker() {
        return;
    }
    struct Restore(Vec<(&'static str, Option<std::ffi::OsString>)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            for (name, value) in &self.0 {
                match value {
                    Some(value) => crate::core::child_env::set_var(name, value),
                    None => crate::core::child_env::remove_var(name),
                }
            }
        }
    }
    let state = state();
    state.declare_installed(&[AgentType::ClaudeCode]);
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::migrate_agent_switches(conn, &[("ClaudeCode".into(), false)])
        })
        .await
        .unwrap();
    state.config.write().await.agents.claude_code.full_access = true;
    let bin = tempfile::tempdir().unwrap();
    let log = bin.path().join("argv.log");
    let script = bin.path().join("claude");
    crate::core::test_mode::write_executable(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}'\n",
            log.display()
        ),
    );
    let _restore = Restore(
        ["PATH", "KRONN_ACP_ADAPTER_CLAUDE", "KRONN_TEMPLATES_DIR"]
            .into_iter()
            .map(|name| (name, crate::core::child_env::var_os(name)))
            .collect(),
    );
    let search_path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
        std::env::split_paths(&crate::core::child_env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    crate::core::child_env::set_var("PATH", search_path);
    crate::core::child_env::remove_var("KRONN_ACP_ADAPTER_CLAUDE");
    crate::core::child_env::set_var(
        "KRONN_TEMPLATES_DIR",
        std::path::Path::new(crate::BACKEND_DIR).join("../templates"),
    );
    for (level, unconfined) in [(None, false), (Some(crate::models::TrustLevel::Full), true)] {
        if let Some(level) = level {
            state
                .db
                .with_conn(move |conn| {
                    crate::db::trust::set_level(
                        conn,
                        crate::models::TrustScope::Instance,
                        None,
                        level,
                        "t",
                    )
                })
                .await
                .unwrap();
        }
        let _ = std::fs::remove_file(&log);
        let events = step_test_events(&state, agent_step(AgentType::ClaudeCode)).await;
        let started = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(
            !started.trim().is_empty(),
            "{level:?}: never started: {events}"
        );
        assert_eq!(
            started.contains("--dangerously-skip-permissions"),
            unconfined,
            "{level:?}: {started}"
        );
    }
    // A workflow held below the instance's Full: its step is tested at its level.
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::set_level(
                conn,
                crate::models::TrustScope::Workflow,
                Some("wf-held"),
                crate::models::TrustLevel::Standard,
                "t",
            )
        })
        .await
        .unwrap();
    let _ = std::fs::remove_file(&log);
    let events =
        step_test_events_in(&state, agent_step(AgentType::ClaudeCode), Some("wf-held")).await;
    let started = std::fs::read_to_string(&log).unwrap_or_default();
    assert!(!started.trim().is_empty(), "never started: {events}");
    assert!(
        !started.contains("--dangerously-skip-permissions"),
        "{started}"
    );
}
