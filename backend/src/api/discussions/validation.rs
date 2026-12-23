//! Stop all validation turns before a project documentation update.
use crate::AppState;

/// KT-1134 — stop every agent still answering in a validation discussion linked
/// to one of the project's audit runs: it writes `docs/`, which the audit
/// starting now owns. Returns the discussions stopped.
pub async fn stop_validation_agents(state: &AppState, project_id: &str) -> Vec<String> {
    let rooms = crate::core::docs_write::active_validation_rooms(state, project_id).await;
    stop_rooms(state, project_id, &rooms).await;
    rooms
}

async fn stop_rooms(state: &AppState, project_id: &str, rooms: &[String]) {
    for id in rooms {
        let _ = super::stop_agent(
            axum::extract::State(state.clone()),
            axum::extract::Path(id.clone()),
        )
        .await;
        tracing::warn!("Stopped the validation agent of discussion {id}: an audit of project {project_id} starts");
    }
}

inventory::submit! {
    crate::core::uplink_state::StopValidationAgents(|state, project, rooms| {
        Box::pin(stop_rooms(state, project, rooms))
    })
}
