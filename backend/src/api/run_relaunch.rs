//! KT-2088 — a finished run launched again from its start
//! ([`crate::workflows::run_relaunch`]).

use std::collections::HashMap;

use axum::extract::{Path, State};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use super::workflows::WorkflowWriter;
use crate::core::bridge_token::{AgentMark, BridgeCaller};
use crate::core::launch_context::LaunchContext;
use crate::models::{ApiErrorCode, ApiResponse, StepAgents, WorkflowRun};
use crate::workflows::run_relaunch::{self, GivenValues, Refusal, RelaunchEffect};
use crate::AppState;

/// What a human reads before relaunching a run.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RelaunchPlan {
    pub workflow_id: String,
    /// The values given at its launch, shown and editable.
    #[ts(type = "Record<string, string>")]
    pub values: HashMap<String, String>,
    /// The values that look secret: given again unless replaced, never shown.
    pub hidden: Vec<String>,
    /// The values Kronn no longer keeps, to type again.
    pub gone: Vec<String>,
    /// The data its trigger gave it, given again as it was.
    pub trigger_fields: Vec<String>,
    /// The steps that may already have had their external effect.
    pub effects: Vec<RelaunchEffect>,
}

#[derive(Default, Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct RelaunchRunRequest {
    /// The values that replace those of the run; a value left out is given
    /// again as it was.
    #[serde(default)]
    #[ts(type = "Record<string, string>")]
    pub variables: HashMap<String, String>,
    /// A human read which steps may repeat their external effect.
    #[serde(default)]
    pub effects_confirmed: bool,
}

crate::debug_without_secrets!(RelaunchRunRequest { effects_confirmed; masked: variables });

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RelaunchRunResponse {
    pub run_id: String,
    pub workflow_id: String,
    pub relaunched_from_run_id: String,
}

fn refused<T: Serialize>(refusal: &Refusal) -> Json<ApiResponse<T>> {
    Json(
        ApiResponse::err_coded(refusal.code(), refusal.message())
            .with_error_params(refusal.params()),
    )
}

fn failed<T: Serialize>(error: impl std::fmt::Display) -> Json<ApiResponse<T>> {
    Json(ApiResponse::err_coded(
        ApiErrorCode::Internal,
        format!("Relaunch failed: {error}"),
    ))
}

fn listed(names: impl IntoIterator<Item = String>) -> String {
    let mut names: Vec<String> = names.into_iter().collect();
    names.sort();
    names.join(", ")
}

struct Source {
    run: WorkflowRun,
    given: GivenValues,
    effects: Vec<RelaunchEffect>,
    discussion_id: Option<String>,
}

async fn read_source<T: Serialize>(
    state: &AppState,
    run_id: String,
) -> Result<Source, Box<Json<ApiResponse<T>>>> {
    let secret = state.config.read().await.encryption_secret.clone();
    let key = secret
        .as_deref()
        .and_then(|secret| crate::core::crypto::parse_secret(secret).ok())
        .ok_or_else(|| {
            Box::new(Json(ApiResponse::err_coded(
                ApiErrorCode::SnapshotKeyUnavailable,
                "Snapshot key unavailable",
            )))
        })?;
    let read = state
        .db
        .with_conn(move |conn| {
            let Some(run) = crate::db::workflows::get_run(conn, &run_id)? else {
                return Ok(None);
            };
            let mut given = run_relaunch::given_values(conn, &run_id, &key)?;
            // A value the workflow no longer declares has nowhere to go.
            if let Some(workflow) = crate::db::workflows::get_workflow(conn, &run.workflow_id)? {
                // `current_task` is the item of a manual launch, declared for it alone.
                let used = |name: &String| {
                    name == "current_task" || workflow.variables.iter().any(|v| v.name == *name)
                };
                given.values.retain(|name, _| used(name));
                given.gone.retain(used);
            }
            let discussion_id = run_relaunch::card_discussion(conn, &run_id)?;
            Ok(Some((run, given, discussion_id)))
        })
        .await
        .map_err(|error| Box::new(failed(error)))?;
    let Some((run, given, discussion_id)) = read else {
        return Err(Box::new(Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            "Run not found",
        ))));
    };
    if let Some(refusal) = run_relaunch::refusal(&run) {
        return Err(Box::new(refused(&refusal)));
    }
    let effects = run_relaunch::effects(state, &run)
        .await
        .map_err(|error| Box::new(failed(error)))?;
    Ok(Source {
        run,
        given,
        effects,
        discussion_id,
    })
}

/// GET /api/workflow-runs/{run_id}/relaunch — for a human only: it shows the
/// values the run was launched with.
pub async fn plan(
    State(state): State<AppState>,
    Path(run_id): Path<String>,
    bridge: Option<Extension<BridgeCaller>>,
    marker: AgentMark,
) -> Json<ApiResponse<RelaunchPlan>> {
    if WorkflowWriter::from_caller(&bridge, &marker) != WorkflowWriter::Human {
        return refused(&Refusal::HumanOnly);
    }
    let source = match read_source(&state, run_id).await {
        Ok(source) => source,
        Err(response) => return *response,
    };
    let (secret, values): (HashMap<_, _>, HashMap<_, _>) = source
        .given
        .values
        .into_iter()
        .partition(|(name, value)| run_relaunch::is_secret(name, value));
    let mut hidden: Vec<String> = secret.into_keys().collect();
    hidden.sort();
    Json(ApiResponse::ok(RelaunchPlan {
        workflow_id: source.run.workflow_id.clone(),
        values,
        hidden,
        gone: source.given.gone,
        trigger_fields: run_relaunch::trigger_fields(&source.run)
            .into_iter()
            .map(|(name, _)| name)
            .collect(),
        effects: source.effects,
    }))
}

/// POST /api/workflow-runs/{run_id}/relaunch — a new run of the same workflow
/// with the values of this one, linked to it.
pub async fn relaunch(
    State(state): State<AppState>,
    Path(run_id): Path<String>,
    bridge: Option<Extension<BridgeCaller>>,
    marker: AgentMark,
    Json(request): Json<RelaunchRunRequest>,
) -> Json<ApiResponse<RelaunchRunResponse>> {
    let agent = WorkflowWriter::from_caller(&bridge, &marker) == WorkflowWriter::Agent;
    let source = match read_source(&state, run_id).await {
        Ok(source) => source,
        Err(response) => return *response,
    };
    // Only a human confirms running again a step whose external effect may
    // already have happened (owner's decision, 21/12 and 25/12).
    if !source.effects.is_empty() && (agent || !request.effects_confirmed) {
        let steps = source.effects.iter().map(|effect| &effect.step_name);
        return refused(&Refusal::Effects {
            steps: steps.cloned().collect::<Vec<_>>().join(", "),
            agent,
        });
    }
    let left_out = |name: &String| !request.variables.contains_key(name);
    let gone = listed(source.given.gone.iter().filter(|n| left_out(n)).cloned());
    if !gone.is_empty() {
        return refused(&Refusal::ValuesGone(gone));
    }
    if agent {
        // Beside values the agent chooses, a secret could be sent anywhere.
        let secrets = source.given.values.iter();
        let secrets =
            secrets.filter(|(name, value)| left_out(name) && run_relaunch::is_secret(name, value));
        // What the trigger gave is read the same way: a secret stays with humans.
        let fields = run_relaunch::trigger_fields(&source.run).into_iter();
        let fields = fields.filter(|(name, value)| match value.as_str() {
            Some(text) => run_relaunch::is_secret(name, text),
            None => run_relaunch::is_secret(name, &value.to_string()),
        });
        let secrets = secrets.map(|(name, _)| name.clone());
        let secrets = listed(secrets.chain(fields.map(|(name, _)| name)));
        if !secrets.is_empty() {
            return refused(&Refusal::Secrets(secrets));
        }
    }
    let mut variables = source.given.values;
    variables.extend(request.variables);
    let step_agents = match step_agents_of(&source.run) {
        Ok(step_agents) => step_agents,
        Err(error) => return failed(error),
    };
    let launch = LaunchContext {
        discussion_id: source.discussion_id,
        // Refused rather than moved to another project.
        requested_project_id: source.run.project_id.clone(),
        relaunched_from_run_id: Some(source.run.id.clone()),
        trigger_fields: run_relaunch::trigger_fields(&source.run),
        step_agents,
        ..Default::default()
    };
    let opener = bridge.map(|Extension(caller)| caller.trust_origin());
    // On its own task: a client that leaves cannot stop it between the new run
    // and its start.
    let created = tokio::spawn(create(state, source.run, variables, launch, opener, agent)).await;
    match created {
        Ok(response) => response,
        Err(error) => failed(error),
    }
}

/// The agents chosen for the run's steps at its launch (KT-1025).
fn step_agents_of(run: &WorkflowRun) -> serde_json::Result<StepAgents> {
    let chosen = run
        .trigger_context
        .as_ref()
        .and_then(|context| context.get(crate::workflows::step_agents::TRIGGER_CONTEXT_KEY));
    match chosen {
        Some(chosen) => serde_json::from_value(chosen.clone()),
        None => Ok(Default::default()),
    }
}

async fn create(
    state: AppState,
    source: WorkflowRun,
    variables: HashMap<String, String>,
    launch: LaunchContext,
    opener: Option<crate::db::trust::TrustOrigin>,
    by_agent: bool,
) -> Json<ApiResponse<RelaunchRunResponse>> {
    use crate::db::trust::{forget_opener, record_opener, Opened};
    let new_run_id = uuid::Uuid::new_v4().to_string();
    // A run an agent starts is held to its level, as by `workflow_trigger`.
    let held = opener.is_some();
    if let Some(opener) = opener {
        let opened = new_run_id.clone();
        let recorded = state
            .db
            .with_conn(move |conn| record_opener(conn, Opened::Run(&opened), &opener))
            .await;
        if let Err(error) = recorded {
            return failed(error);
        }
    }
    let created = super::workflows::create_manual_run_coded(
        &state,
        &source.workflow_id,
        variables,
        Default::default(),
        launch,
        new_run_id.clone(),
        None,
    )
    .await;
    let (workflow, run) = match created {
        Ok(created) => created,
        Err(error) => {
            if held {
                let _ = state
                    .db
                    .with_conn(move |conn| forget_opener(conn, Opened::Run(&new_run_id)))
                    .await;
            }
            return match run_relaunch::already_refusal(&error) {
                Some(refusal) => refused(&refusal),
                None => Json(crate::workflows::run_preflight::launch_refusal_response(
                    error,
                )),
            };
        }
    };
    let response = RelaunchRunResponse {
        run_id: run.id.clone(),
        workflow_id: run.workflow_id.clone(),
        relaunched_from_run_id: source.id,
    };
    super::workflows::spawn_manual_run(&state, workflow, run, None, by_agent);
    Json(ApiResponse::ok(response))
}
