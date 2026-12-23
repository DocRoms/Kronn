//! Discussion identities and progress events shared by orchestration and workflow steps.
use crate::models::{RunStatus, WorkflowRun, WsMessage};
use crate::AppState;

const DISCUSSION_PREFIX: &str = "wf-delegate-";

pub fn new_delegation_discussion_id() -> String {
    format!("{DISCUSSION_PREFIX}{}", uuid::Uuid::new_v4())
}

pub fn is_delegation_discussion(discussion_id: &str) -> bool {
    discussion_id.starts_with(DISCUSSION_PREFIX)
}

/// Broadcast a batch state that was already persisted by the caller.
///
/// Durable dispatch settlement updates the dispatch job and its parent batch
/// counters in one transaction. Keeping the broadcast separate lets that path
/// notify the UI after commit without incrementing the counters a second time.
pub fn broadcast_batch_progress(state: &AppState, disc_id: &str, updated_run: &WorkflowRun) {
    let is_final = matches!(
        updated_run.status,
        RunStatus::Success | RunStatus::Partial | RunStatus::Failed
    );
    let event = if is_final {
        WsMessage::BatchRunFinished {
            run_id: updated_run.id.clone(),
            discussion_id: disc_id.to_string(),
            batch_name: updated_run.batch_name.clone(),
            batch_total: updated_run.batch_total,
            batch_completed: updated_run.batch_completed,
            batch_failed: updated_run.batch_failed,
        }
    } else {
        WsMessage::BatchRunProgress {
            run_id: updated_run.id.clone(),
            discussion_id: disc_id.to_string(),
            batch_total: updated_run.batch_total,
            batch_completed: updated_run.batch_completed,
            batch_failed: updated_run.batch_failed,
        }
    };
    let _ = state.ws_broadcast.send(event);
    if is_final {
        tracing::info!(
            "Batch run {} finished: {}/{} ok, {} failed",
            updated_run.id,
            updated_run.batch_completed,
            updated_run.batch_total,
            updated_run.batch_failed
        );
    }
}
