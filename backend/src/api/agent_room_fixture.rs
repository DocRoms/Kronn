//! Fixtures of the room tool tests, on either side of the crate limit.
use crate::agents::tools::{ToolCall, ToolExecutor, ToolOutcome};
use crate::api::agent_tools::KronnToolExecutor;
use crate::models::AgentType;
use crate::workflows::step_room::{activate, StepRoomActivation};
use crate::workflows::template::TemplateContext;
use crate::AppState;
use serde_json::Value;
use std::sync::Arc;

pub(crate) const NOW: &str = "2026-01-01T00:00:00Z";

pub(crate) async fn state() -> AppState {
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    db.with_conn(|conn| {
        for room in ["room-a", "room-b"] {
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at) VALUES (?1, ?1, ?2, ?2)",
                rusqlite::params![room, NOW],
            )?;
        }
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
             VALUES ('workflow-1', 'Framing', '{}', '[]', ?1, ?1)",
            [NOW],
        )?;
        conn.execute(
            "INSERT INTO workflow_runs (id, workflow_id, status, started_at)
             VALUES ('run-1', 'workflow-1', 'Running', ?1)",
            [NOW],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        )),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

pub(crate) fn step(agent: AgentType, room_id: Option<&str>) -> crate::models::WorkflowStep {
    crate::models::WorkflowStep {
        name: "analyse".into(),
        step_type: crate::models::StepType::Agent,
        prompt_template: "go".into(),
        agent,
        room_id: room_id.map(str::to_owned),
        ..Default::default()
    }
}

pub(crate) async fn activation(state: &AppState, agent: AgentType) -> StepRoomActivation {
    let mut ctx = TemplateContext::new();
    ctx.set("room", "room-a");
    activate(
        &state.workflow_step_rooms,
        &state.db,
        "run-1",
        None,
        &step(agent, Some("{{room}}")),
        &ctx,
    )
    .await
    .unwrap()
    .expect("a step with a room is activated")
}

pub(crate) fn executor(state: &AppState, activation: &StepRoomActivation) -> Arc<dyn ToolExecutor> {
    KronnToolExecutor::workflow_room_arc(
        state.clone(),
        None,
        "run-1".into(),
        "analyse".into(),
        activation.member().cloned(),
        None,
    )
}

pub(crate) async fn call(executor: &dyn ToolExecutor, name: &str, arguments: Value) -> ToolOutcome {
    executor
        .execute(&ToolCall {
            id: name.into(),
            name: name.into(),
            arguments,
        })
        .await
}

pub(crate) fn names(executor: &dyn ToolExecutor) -> Vec<String> {
    executor
        .catalogue()
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
        .collect()
}

pub(crate) fn question(key: &str) -> String {
    format!(
        "Analysis done.\n\n```kronn-question\n{{\"version\":1,\"key\":\"{key}\",\
         \"question\":\"Which scope?\",\"options\":[{{\"id\":\"a\",\"label\":\"A\"}},\
         {{\"id\":\"b\",\"label\":\"B\"}}]}}\n```"
    )
}

pub(crate) async fn messages(
    state: &AppState,
    room: &'static str,
) -> Vec<crate::models::DiscussionMessage> {
    state
        .db
        .with_read_conn(move |conn| crate::db::discussions::list_messages(conn, room))
        .await
        .unwrap()
}
