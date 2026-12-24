//! As `uplink`, for the calls that carry the application state.
#![allow(clippy::type_complexity)] // each hook states its whole signature

use crate::agents::tools::ToolExecutor;
use crate::models::{AgentType, ApiResponse, CreateDiscussionRequest, Discussion};
use crate::workflows::step_room::StepRoomMember;
use crate::AppState;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

pub type Async<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Creates a discussion as the HTTP endpoint does.
pub struct DiscussionCreate(
    pub fn(AppState, CreateDiscussionRequest) -> Async<'static, ApiResponse<Discussion>>,
);
inventory::collect!(DiscussionCreate);

/// Offers an escalated execution to the next agent of its fallback chain.
pub struct EscalatedFallback(
    pub for<'a> fn(&'a AppState, &'a str, Option<Vec<AgentType>>) -> Async<'a, anyhow::Result<bool>>,
);
inventory::collect!(EscalatedFallback);

/// The Kronn tools of a workflow Agent step:
/// (state, project, run, step name, room member, the directory the step runs in).
pub struct WorkflowRoomTools(
    pub  fn(
        AppState,
        Option<String>,
        String,
        String,
        Option<StepRoomMember>,
        Option<std::path::PathBuf>,
    ) -> Arc<dyn ToolExecutor>,
);
inventory::collect!(WorkflowRoomTools);

/// The Kronn tools of a step run from its Test button:
/// (state, project, step name, dry run).
pub struct WorkflowTestTools(
    pub fn(AppState, Option<String>, String, bool) -> Arc<dyn ToolExecutor>,
);
inventory::collect!(WorkflowTestTools);

/// Posts a message in the room an Agent step joined, as that step's agent and
/// through the same path as `disc_append`.
pub struct StepRoomAppend(
    pub fn(AppState, StepRoomMember, String) -> Async<'static, Result<serde_json::Value, String>>,
);
inventory::collect!(StepRoomAppend);

/// Stop the project's validation turns while a documentation writer holds the lease.
pub struct StopValidationAgents(
    pub for<'a> fn(&'a AppState, &'a str, &'a [String]) -> Async<'a, ()>,
);
inventory::collect!(StopValidationAgents);

/// Save a reviewed briefing before the discussion reports completion.
pub struct CompleteReviewedBriefing(
    pub  fn(
        &AppState,
        String,
        std::path::PathBuf,
        std::path::PathBuf,
    ) -> Async<'_, Result<(), String>>,
);
inventory::collect!(CompleteReviewedBriefing);

/// Reads the model list of a named HTTP connection again when it is stale
/// (KT-2058): (state, connection id).
pub struct HttpCatalogRefresh(pub fn(AppState, String) -> Async<'static, ()>);
inventory::collect!(HttpCatalogRefresh);

/// Before a launch on `runtime_target_id`: a stale HTTP catalogue is read again,
/// as a CLI's is. Anything else, and a provider that does not answer, changes
/// nothing: the launch decides on what is known.
pub async fn refresh_stale_http_catalog(state: &AppState, runtime_target_id: &str) {
    let Some(id) = runtime_target_id.strip_prefix("http:") else {
        return;
    };
    if let Some(hook) = crate::core::uplink::linked::<HttpCatalogRefresh>() {
        (hook.0)(state.clone(), id.to_string()).await;
    }
}
