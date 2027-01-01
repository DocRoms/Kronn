//! KT-2523 — `kronn.data.refresh(name)`: runs the workflow that fills a dataset of a page.
//! The page names a dataset and nothing else. What runs, and whether a person has to confirm
//! it first, is decided here.
use axum::{
    extract::{Path, State},
    Extension, Json,
};
use rusqlite::Connection;
use sha2::{Digest, Sha256};

use crate::core::bridge_token::{agent_authored, AgentMark, BridgeCaller};
use crate::core::launch_context::LaunchContext;
use crate::db::discussion_actions::{DiscussionActionKind, DiscussionActionValueProvenance};
use crate::db::live_page_actions::{LaunchLivePageActionRequest, LivePageAction};
use crate::db::live_pages::datasets::producers;
use crate::models::{
    ApiErrorCode, ApiResponse, DatasetRefreshRefusal, LivePage, LivePageDatasetRefresh,
    PromptVariableSource, RefreshLivePageDatasetRequest, Workflow,
};
use crate::AppState;
use DatasetRefreshRefusal::*;

type Answer = ApiResponse<LivePageDatasetRefresh>;

/// The workflow or the page moved between the card and the run.
const MOVED: &str = "refresh_moved";

fn refused(reason: DatasetRefreshRefusal, message: impl Into<String>) -> Answer {
    ApiResponse::ok(LivePageDatasetRefresh::Refused {
        reason,
        message: message.into(),
    })
}

/// The one workflow that fills the dataset, or why there is none to run.
fn producer(
    conn: &Connection,
    page_id: &str,
    dataset: &str,
) -> anyhow::Result<Result<(LivePage, Workflow), (DatasetRefreshRefusal, String)>> {
    let Some((page, mut found)) = producers(conn, page_id, dataset)? else {
        return Ok(Err((
            NotFound,
            format!("This page has no data \"{dataset}\""),
        )));
    };
    Ok(match (found.pop(), found.len()) {
        (Some(workflow), 0) => Ok((page, workflow)),
        (None, _) => Err((
            NoProducer,
            format!("No enabled workflow fills \"{dataset}\""),
        )),
        _ => Err((
            MultipleProducers,
            format!("Several workflows fill \"{dataset}\""),
        )),
    })
}

/// What a card shows, in one value: the page as published and the workflow as written.
fn seen(page: &LivePage, dataset: &str, workflow: &Workflow) -> anyhow::Result<String> {
    let shown = serde_json::json!([
        page.id,
        page.project_id,
        page.current_revision_id,
        dataset,
        workflow
    ]);
    let digest = Sha256::digest(serde_json::to_vec(&shown)?);
    Ok(digest.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The approved action that stands for a refresh: the only one that runs this workflow, and
/// that no row of the page has to complete.
fn stands_for(actions: Vec<LivePageAction>, approved: &[String]) -> Option<String> {
    let mut actions = actions.into_iter().filter(|a| approved.contains(&a.id));
    let only = actions.next().filter(|_| actions.next().is_none())?;
    let by_row = only.values.iter().any(|value| {
        let source = value.source_ref.as_deref().unwrap_or_default();
        value.provenance == DiscussionActionValueProvenance::DynamicBinding
            && source.contains("find(")
    });
    (!by_row).then_some(only.id)
}

pub async fn refresh(
    State(state): State<AppState>,
    bridge: Option<Extension<BridgeCaller>>,
    marker: AgentMark,
    Path((id, name)): Path<(String, String)>,
    Json(request): Json<RefreshLivePageDatasetRequest>,
) -> Json<Answer> {
    if agent_authored(&bridge, &marker) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "Only the page a person has open asks for fresh data",
        ));
    }
    Json(answer(&state, id, name, request.confirmed).await)
}

async fn answer(state: &AppState, id: String, name: String, confirmed: Option<String>) -> Answer {
    let failed = |error: anyhow::Error| {
        ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Unable to refresh the data: {error}"),
        )
    };
    let (page_id, dataset) = (id.clone(), name.clone());
    let found = state
        .db
        .with_read_conn(move |conn| {
            let (page, workflow) = match producer(conn, &page_id, &dataset)? {
                Ok(found) => found,
                Err(refusal) => return Ok(Err(refusal)),
            };
            let seen = seen(&page, &dataset, &workflow)?;
            let mut actions = crate::db::live_page_actions::list_for_live_page(conn, &page.id)?;
            actions.retain(|action| {
                action.kind == DiscussionActionKind::Workflow && action.target_id == workflow.id
            });
            Ok(Ok((page, workflow, seen, actions)))
        })
        .await;
    let (page, workflow, seen, actions) = match found {
        Ok(Ok(found)) => found,
        Ok(Err((reason, message))) => return refused(reason, message),
        Err(error) => return failed(error),
    };
    if confirmed.as_ref() == Some(&seen) {
        return launch(state, page, workflow, name, seen).await;
    }
    // A card already showed: a person decides, no approval takes over meanwhile.
    if confirmed.is_none() && !actions.is_empty() {
        let Json(trusts) =
            super::live_page_actions::trusts_for_live_page(State(state.clone()), Path(id)).await;
        let trusts = trusts.data.unwrap_or_default().into_iter();
        let approved: Vec<_> = trusts.filter(|t| t.active).map(|t| t.action_id).collect();
        if let Some(action) = stands_for(actions, &approved) {
            if let Some(answer) = launch_approved(state, action).await {
                return answer;
            }
        }
    }
    let missing: Vec<_> = (workflow.variables.iter())
        .filter(|variable| {
            let source = variable.source.clone().unwrap_or_default();
            variable.required
                && source == PromptVariableSource::UserInput
                && variable.default_input_value().is_none()
        })
        .map(|variable| variable.name.as_str())
        .collect();
    if !missing.is_empty() {
        let names = missing.join(", ");
        return refused(MissingVariables, format!("The workflow needs: {names}"));
    }
    ApiResponse::ok(LivePageDatasetRefresh::Confirm {
        workflow_name: workflow.name,
        seen,
    })
}

/// Under the approval a person gave that action, which its launch checks again. `None` when it
/// no longer holds: the card asks.
async fn launch_approved(state: &AppState, action: String) -> Option<Answer> {
    let request = LaunchLivePageActionRequest {
        variables: Default::default(),
        bindings: Default::default(),
        step_agents: None,
        trusted: Some(true),
    };
    let Json(launched) =
        super::live_page_actions::launch(State(state.clone()), Path(action), Json(request)).await;
    let Some(launch) = launched.data.filter(|_| launched.success) else {
        let message = launched.error.unwrap_or_default();
        if message.contains("rate_limited") {
            return Some(refused(Busy, "This data was asked for a moment ago"));
        }
        // It may be running: nothing starts it again.
        return (launched.error_code.as_deref() == Some("launch_outcome_unknown"))
            .then(|| ApiResponse::err_coded(ApiErrorCode::LaunchOutcomeUnknown, message));
    };
    let diagnostic = launch.diagnostic.unwrap_or_default();
    Some(match launch.shared_run_id {
        Some(run_id) => ApiResponse::ok(LivePageDatasetRefresh::Launched { run_id }),
        None => refusal_of(diagnostic),
    })
}

fn refusal_of(error: String) -> Answer {
    if error.contains("Concurrency limit reached") {
        return refused(Busy, "This workflow is already running");
    }
    if error.contains("preflight_failed:") {
        return refused(
            MissingVariables,
            "The workflow needs values it does not have",
        );
    }
    refused(Failed, error)
}

/// Whether what the card showed is still there, and is what will run: `snapshot` was read before
/// this transaction, and may be older than what it finds.
fn admitted(
    conn: &Connection,
    page_id: &str,
    dataset: &str,
    snapshot: &Workflow,
    shown: &str,
) -> anyhow::Result<bool> {
    let Ok((page, now)) = producer(conn, page_id, dataset)? else {
        return Ok(false);
    };
    Ok(seen(&page, dataset, &now)? == shown && seen(&page, dataset, snapshot)? == shown)
}

/// The run a person confirmed: of that workflow, as the card showed it, or none.
async fn launch(
    state: &AppState,
    page: LivePage,
    workflow: Workflow,
    dataset: String,
    shown: String,
) -> Answer {
    let workflow_id = workflow.id;
    let context = LaunchContext::from_live_page(page.project_id);
    let (page_id, name) = (page.id.clone(), dataset.clone());
    let admission: crate::api::workflows::RunAdmission = Box::new(move |conn, snapshot, _| {
        let same = admitted(conn, &page_id, &name, snapshot, &shown)?;
        Ok(same.then_some(()).ok_or_else(|| MOVED.to_string()))
    });
    let task_state = state.clone();
    // In its own task: a browser that leaves does not stop a run half way to its start.
    let task = tokio::spawn(async move {
        let (workflow, run) = crate::api::workflows::create_manual_run_coded(
            &task_state,
            &workflow_id,
            Default::default(),
            Default::default(),
            context,
            uuid::Uuid::new_v4().to_string(),
            Some(admission),
        )
        .await?;
        let run_id = run.id.clone();
        crate::api::workflows::spawn_manual_run(&task_state, workflow, run, None, false);
        Ok::<_, String>(run_id)
    });
    match task.await {
        Ok(Ok(run_id)) => ApiResponse::ok(LivePageDatasetRefresh::Launched { run_id }),
        Ok(Err(error)) if error == MOVED => refused(
            Failed,
            "The page or the workflow changed since it was shown: ask again",
        ),
        Ok(Err(error)) => refusal_of(error),
        Err(_) => ApiResponse::err_coded(
            ApiErrorCode::LaunchOutcomeUnknown,
            "Kronn could not confirm whether the workflow started",
        ),
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "page_refresh_tests.rs"]
mod tests;
