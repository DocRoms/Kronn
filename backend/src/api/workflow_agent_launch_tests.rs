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
     created: Kiro is turned off. Install or enable the agent in Settings › Agents and \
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
