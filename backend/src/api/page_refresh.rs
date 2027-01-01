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
use crate::core::project_profile::ProfileSnapshots;
use crate::db::discussion_actions::{DiscussionActionKind, DiscussionActionValueProvenance};
use crate::db::live_page_action_trusts::LivePageActionTrustRefusal;
use crate::db::live_page_actions::{LaunchLivePageActionRequest, LivePageAction};
use crate::db::live_page_approvals::{self as approvals, Hold, Key, Print};
use crate::db::live_pages::datasets::producers;
use crate::models::{
    ApiErrorCode, ApiResponse, DatasetRefreshRefusal, LivePage, LivePageApprovalKind,
    LivePageDatasetRefresh, PromptVariableSource, RefreshLivePageDatasetRequest, Workflow,
};
use crate::AppState;
use DatasetRefreshRefusal::*;

type Answer = ApiResponse<LivePageDatasetRefresh>;

/// The workflow or the page moved between the card and the run.
const MOVED: &str = "refresh_moved";
/// What a person had let run without a card is not what would run now.
const NOT_ALLOWED: &str = "no_longer_allowed";
const TOO_SOON: &str = "refresh_too_soon";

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

/// What a refresh runs beyond its workflow, in one value: what an approval covers, or why it
/// covers nothing.
fn covered(print: &Result<Print, LivePageActionTrustRefusal>) -> String {
    match print {
        Ok(print) => print.fingerprint.clone(),
        Err(reason) => reason.as_db_str().to_owned(),
    }
}

/// What a card shows, in one value: the page as published, the workflow as written and what it
/// runs in turn.
fn seen(
    page: &LivePage,
    dataset: &str,
    workflow: &Workflow,
    covered: &str,
) -> anyhow::Result<String> {
    let shown = serde_json::json!([
        page.id,
        page.project_id,
        page.current_revision_id,
        dataset,
        workflow,
        covered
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
    Json(answer(&state, id, name, request).await)
}

async fn answer(
    state: &AppState,
    id: String,
    name: String,
    request: RefreshLivePageDatasetRequest,
) -> Answer {
    let RefreshLivePageDatasetRequest {
        confirmed,
        remember,
    } = request;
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
            let mut actions = crate::db::live_page_actions::list_for_live_page(conn, &page.id)?;
            actions.retain(|action| {
                action.kind == DiscussionActionKind::Workflow && action.target_id == workflow.id
            });
            let approval = approvals::find(conn, key(&page.id, &dataset, &workflow.id))?;
            Ok(Ok((page, workflow, actions, approval)))
        })
        .await;
    let (page, workflow, actions, approval) = match found {
        Ok(Ok(found)) => found,
        Ok(Err((reason, message))) => {
            // The data or its one workflow is gone: what comes back later is asked again.
            let drop = move |conn: &Connection| approvals::forget_refresh(conn, &id, &name);
            return match state.db.with_conn(drop).await {
                Ok(()) => refused(reason, message),
                Err(error) => failed(error),
            };
        }
        Err(error) => return failed(error),
    };
    let (seen, print) = match offer(state, &page, &name, &workflow).await {
        Ok(offer) => offer,
        Err(error) => return failed(error),
    };
    if confirmed.as_ref() == Some(&seen) {
        let remember = remember.then(|| uuid::Uuid::new_v4().to_string());
        let allowed = Allowed::Card { seen, remember };
        return launch(state, page, workflow, name, allowed).await;
    }
    if let Some(approval) = approval.filter(|_| confirmed.is_none()) {
        let allowed = Allowed::Before(approval.clone());
        let launched = launch(state, page.clone(), workflow.clone(), name.clone(), allowed).await;
        let withdrawn = matches!(&launched.data, Some(LivePageDatasetRefresh::Refused { message, .. })
            if message == NOT_ALLOWED);
        if !withdrawn {
            return launched;
        }
        // It covered something else: it is withdrawn, and the card asks.
        let page_id = page.id.clone();
        let drop = move |conn: &Connection| approvals::revoke(conn, &page_id, &approval);
        if let Err(error) = state.db.with_conn(drop).await {
            return failed(error);
        }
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
    let (also_runs, always_asks) = match print {
        Ok(print) => (print.also_runs, None),
        Err(reason) => (Vec::new(), Some(reason.as_db_str().to_owned())),
    };
    ApiResponse::ok(LivePageDatasetRefresh::Confirm {
        workflow_name: workflow.name,
        seen,
        also_runs,
        can_remember: always_asks.is_none(),
        always_asks,
    })
}

type Offer = (String, Result<Print, LivePageActionTrustRefusal>);

/// What the card says, with the repository profiles as they are now: the transaction that
/// starts the run compares it with what it finds.
async fn offer(
    state: &AppState,
    page: &LivePage,
    dataset: &str,
    workflow: &Workflow,
) -> anyhow::Result<Offer> {
    let targets = [&page.project_id, &workflow.project_id];
    let targets = targets.map(|project| (workflow.clone(), project.clone()));
    let profiles = crate::core::project_profile::resolve_for(&state.db, targets.into()).await?;
    let (page, dataset, workflow) = (page.clone(), dataset.to_owned(), workflow.clone());
    let read = move |conn: &Connection| {
        let print = approvals::refresh_print(conn, &page.id, &dataset, &workflow, &profiles)?;
        let seen = seen(&page, &dataset, &workflow, &covered(&print))?;
        Ok((seen, print))
    };
    state.db.with_read_conn(read).await
}

/// Under the approval a person gave that action, which its launch checks again. `None` when it
/// no longer holds: the card asks.
async fn launch_approved(state: &AppState, action: String) -> Option<Answer> {
    let request = LaunchLivePageActionRequest {
        variables: Default::default(),
        bindings: Default::default(),
        step_agents: None,
        trusted: Some(true),
        approval_id: None,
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
    covered: &str,
    shown: &str,
) -> anyhow::Result<bool> {
    let Ok((page, now)) = producer(conn, page_id, dataset)? else {
        return Ok(false);
    };
    let same = |workflow| anyhow::Ok(seen(&page, dataset, workflow, covered)? == shown);
    Ok(same(&now)? && same(snapshot)?)
}

/// What lets a refresh run: the card a person has just confirmed, or one they let it skip.
enum Allowed {
    Card {
        seen: String,
        /// The approval this card gives too, by its id to come.
        remember: Option<String>,
    },
    Before(String),
}

fn key<'a>(page_id: &'a str, dataset: &'a str, workflow_id: &'a str) -> Key<'a> {
    Key {
        page_id,
        kind: LivePageApprovalKind::Refresh,
        subject: dataset,
        decision: "",
        workflow_id,
        run_project: "",
    }
}

/// The last check, in the transaction that inserts the run of `snapshot`.
fn check(
    conn: &Connection,
    page_id: &str,
    dataset: &str,
    snapshot: &Workflow,
    profiles: &ProfileSnapshots,
    allowed: &Allowed,
) -> anyhow::Result<Result<(), String>> {
    let print = approvals::refresh_print(conn, page_id, dataset, snapshot, profiles)?;
    let covered = covered(&print);
    match allowed {
        Allowed::Card { seen, remember } => {
            if !admitted(conn, page_id, dataset, snapshot, &covered, seen)? {
                return Ok(Err(MOVED.into()));
            }
            if let Some(id) = remember {
                let Ok(print) = print else {
                    return Ok(Err(MOVED.into()));
                };
                approvals::remember(conn, id, key(page_id, dataset, &snapshot.id), &print)?;
            }
        }
        Allowed::Before(approval) => {
            // Still the one workflow that fills it, as it is about to run.
            let Ok((page, now)) = producer(conn, page_id, dataset)? else {
                return Ok(Err(NOT_ALLOWED.into()));
            };
            let as_shown = |workflow| seen(&page, dataset, workflow, &covered);
            let same = as_shown(&now)? == as_shown(snapshot)?;
            let held = match print {
                Ok(print) if same => approvals::hold(conn, approval, &print, true)?,
                _ => Hold::No,
            };
            match held {
                Hold::Yes => {}
                Hold::TooSoon => return Ok(Err(TOO_SOON.into())),
                Hold::No => return Ok(Err(NOT_ALLOWED.into())),
            }
        }
    }
    Ok(Ok(()))
}

/// The run of a refresh, held to what allowed it.
async fn launch(
    state: &AppState,
    page: LivePage,
    workflow: Workflow,
    dataset: String,
    allowed: Allowed,
) -> Answer {
    let workflow_id = workflow.id;
    let mut context = LaunchContext::from_live_page(page.project_id);
    let approval = match &allowed {
        Allowed::Card { remember, .. } => remember.as_ref(),
        Allowed::Before(approval) => Some(approval),
    };
    if let Some(approval) = approval {
        // A run it starts in turn is checked against the same approval.
        let launch = format!("{}{approval}", approvals::REFRESH_LAUNCH);
        let field = crate::workflows::trigger_workflow_step::trusted_launch_field(&launch);
        context.trigger_fields.extend([field]);
    }
    let (page_id, name) = (page.id.clone(), dataset.clone());
    let admission: crate::api::workflows::RunAdmission =
        Box::new(move |conn, snapshot, profiles| {
            check(conn, &page_id, &name, snapshot, profiles, &allowed)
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
        Ok(Err(error)) if error == TOO_SOON => {
            refused(Busy, "This data was asked for a moment ago")
        }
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
