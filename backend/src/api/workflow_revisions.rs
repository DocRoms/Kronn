//! The history of a workflow (KT-2522): read by the page and the agents, put back or taken
//! out by a person only.

use axum::extract::{Path, State};
use axum::Json;

use super::workflows::{keep_human_approvals, update_written, WorkflowWriter};
use crate::core::bridge_token::{agent_authored, AgentMark, BridgeCaller};
use crate::core::workflow_folder::DEFINITION;
use crate::db::workflow_revisions::{self as revisions, Reader};
use crate::models::{
    ApiErrorCode, ApiResponse, UpdateWorkflowRequest, Workflow, WorkflowRevision,
    WorkflowRevisionSummary,
};
use crate::workflows::shadow::keep_stored_shadows;
use crate::AppState;

const HUMAN_ONLY: &str = "Only a person puts a revision back or removes one: read it with \
    workflow_get({revision}) and save the change with workflow_update.";

type Bridge = Option<axum::Extension<BridgeCaller>>;

fn read_failed<T: serde::Serialize>(error: impl std::fmt::Display) -> Json<ApiResponse<T>> {
    Json(ApiResponse::err_coded(
        ApiErrorCode::WorkflowReadFailed,
        format!("{error:#}"),
    ))
}

fn missing<T: serde::Serialize>() -> Json<ApiResponse<T>> {
    Json(ApiResponse::err_coded(
        ApiErrorCode::NotFound,
        "This revision does not exist, was removed, or was written while the workflow was in \
         another project",
    ))
}

fn reader(bridge: &Bridge) -> Reader {
    match bridge {
        Some(axum::Extension(caller)) if !caller.full_access => Reader::Scoped,
        _ => Reader::Any,
    }
}

/// `GET /api/workflows/{id}/revisions`, newest first.
pub async fn list(
    State(state): State<AppState>,
    bridge: Bridge,
    Path(id): Path<String>,
) -> Json<ApiResponse<Vec<WorkflowRevisionSummary>>> {
    list_as(state, id, reader(&bridge)).await
}

pub async fn list_as(
    state: AppState,
    id: String,
    reader: Reader,
) -> Json<ApiResponse<Vec<WorkflowRevisionSummary>>> {
    let listed = state
        .db
        .with_conn(move |conn| {
            // A workflow never saved since the update shows its present definition.
            match revisions::current(conn, &id)? {
                Some(_) => revisions::list(conn, &id, reader).map(Some),
                None => Ok(None),
            }
        })
        .await;
    match listed {
        Ok(Some(found)) => Json(ApiResponse::ok(found)),
        Ok(None) => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Workflow not found",
        )),
        Err(error) => read_failed(error),
    }
}

/// `GET /api/workflows/{id}/revisions/{revision}`, its files with their text.
pub async fn get(
    State(state): State<AppState>,
    bridge: Bridge,
    Path((id, revision)): Path<(String, u32)>,
) -> Json<ApiResponse<WorkflowRevision>> {
    get_as(state, id, revision, reader(&bridge)).await
}

pub async fn get_as(
    state: AppState,
    id: String,
    revision: u32,
    reader: Reader,
) -> Json<ApiResponse<WorkflowRevision>> {
    let found = state
        .db
        .with_read_conn(move |conn| {
            let Some(past) = revisions::get(conn, &id, revision, reader)? else {
                return Ok(None);
            };
            let mut contents = past.files;
            let definition = contents.remove(DEFINITION).unwrap_or_default();
            Ok(Some(WorkflowRevision {
                summary: past.summary,
                definition: serde_json::from_str(&definition)?,
                contents,
            }))
        })
        .await;
    match found {
        Ok(Some(found)) => Json(ApiResponse::ok(found)),
        Ok(None) => missing(),
        Err(error) => read_failed(error),
    }
}

/// `DELETE /api/workflows/{id}/revisions/{revision}`.
pub async fn delete(
    State(state): State<AppState>,
    bridge: Bridge,
    marker: AgentMark,
    Path((id, revision)): Path<(String, u32)>,
) -> Json<ApiResponse<()>> {
    if agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowEnableHuman,
            HUMAN_ONLY,
        ));
    }
    let gone = state
        .db
        .with_conn(move |conn| revisions::delete(conn, &id, revision))
        .await;
    match gone {
        Ok(true) => Json(ApiResponse::ok(())),
        Ok(false) => missing(),
        Err(error) => read_failed(error),
    }
}

/// The save that gives `stored` the definition of `past`: every field is set, and those a
/// revision does not hold are left as they are.
fn save_of(stored: &Workflow, mut past: Workflow, revision: u32) -> UpdateWorkflowRequest {
    for (steps, stored) in [
        (&mut past.steps, &stored.steps),
        (&mut past.on_failure, &stored.on_failure),
    ] {
        keep_human_approvals(steps, stored);
        keep_stored_shadows(steps, stored);
    }
    UpdateWorkflowRequest {
        name: Some(past.name),
        project_id: None,
        trigger: Some(past.trigger),
        steps: Some(past.steps),
        actions: Some(past.actions),
        safety: Some(past.safety),
        workspace_config: past.workspace_config,
        concurrency_limit: past.concurrency_limit,
        concurrency_key: Some(past.concurrency_key),
        guards: past.guards,
        artifacts: Some(past.artifacts),
        on_failure: Some(past.on_failure),
        exec_allowlist: Some(past.exec_allowlist),
        variables: Some(past.variables),
        enabled: None,
        pinned: None,
        project_scope: None,
        retention: None,
        refs: Some(past.refs),
        expected_updated_at: None,
        restored_from: Some(revision),
    }
}

/// `POST /api/workflows/{id}/revisions/{revision}/restore`: an ordinary save, with every
/// check of one, that makes a new revision. Approvals given to past lines do not come back.
pub async fn restore(
    State(state): State<AppState>,
    bridge: Bridge,
    marker: AgentMark,
    Path((id, revision)): Path<(String, u32)>,
) -> Json<ApiResponse<Workflow>> {
    if agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::WorkflowEnableHuman,
            HUMAN_ONLY,
        ));
    }
    let workflow_id = id.clone();
    let read = state
        .db
        .with_conn(move |conn| {
            let Some(past) = revisions::get(conn, &workflow_id, revision, Reader::Any)? else {
                return Ok(None);
            };
            let stored = crate::db::workflows::get_workflow(conn, &workflow_id)?;
            let written = crate::db::workflows::written_revision(conn, &workflow_id)?;
            let Some((stored, written)) = stored.zip(written) else {
                return Ok(None);
            };
            let past = revisions::put_back(&stored, &past.files)?;
            Ok(Some((save_of(&stored, past, revision), written)))
        })
        .await;
    match read {
        Ok(Some((save, written))) => {
            let human = WorkflowWriter::Human;
            update_written(state, id, save, human, None, Some(written), false).await
        }
        Ok(None) => missing(),
        Err(error) => read_failed(error),
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "workflow_revisions_tests.rs"]
mod tests;
