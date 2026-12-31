//! ComfyUI workflows a person brings (KT-2729). An agent may prepare one; only a person
//! approves what runs, and approves it again when the graph or its address changes.

use std::collections::BTreeMap;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::Json;
use chrono::Utc;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;
use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use super::assets::Caller;
use super::media::{GenerateMediaRequest, Prepared};
use crate::core::comfyui_graph as graphs;
use crate::db::media_workflows::{self as store, Origin, StoredGraph};
use crate::models::{
    ApiErrorCode, ApiResponse, GraphDefinition, GraphInput, GraphInputKind, GraphMissing,
    GraphOutput, GraphRun, GraphSuccess, MediaModality, MediaParams, MediaReferenceMode,
    SavedGraph, GRAPH_MODEL_PREFIX,
};
use crate::AppState;

type Answer<T> = Json<ApiResponse<T>>;
/// `/object_info` of a server with many custom nodes weighs several megabytes.
const READ_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_ANSWER: usize = 64 * 1024 * 1024;
const RECENT: usize = 20;
const DEFAULT_TIMEOUT_SECS: u32 = 3600;

fn refuse<T: Serialize>(message: impl Into<String>) -> Answer<T> {
    Json(ApiResponse::err_coded(ApiErrorCode::MediaOptions, message))
}

fn unread<T: Serialize>(error: impl std::fmt::Display) -> Answer<T> {
    refuse(format!("the saved workflows could not be read: {error}"))
}

/// The address a version runs at now.
async fn address(state: &AppState, version: &SavedGraph) -> String {
    let own = version.definition.endpoint.as_deref();
    match own.map(str::trim).filter(|endpoint| !endpoint.is_empty()) {
        Some(own) => own.trim_end_matches('/').to_string(),
        None => super::comfyui::base_url(&state.config.read().await.comfyui),
    }
}

/// The version that may run.
pub struct Approved {
    pub version: SavedGraph,
    pub address: String,
    pub digest: String,
}

/// `None` when nobody approved it, or approved it for another address.
async fn runnable(state: &AppState, stored: &StoredGraph) -> Option<Approved> {
    let version = stored.approved.clone()?;
    let address = address(state, &version).await;
    let digest = graphs::digest(&version.definition, &address);
    (stored.approved_digest.as_deref() == Some(&digest)).then_some(Approved {
        version,
        address,
        digest,
    })
}

/// The approved version `workflow:<id>` names.
pub async fn approved(state: &AppState, model: &str) -> anyhow::Result<Option<Approved>> {
    let Some(id) = model.strip_prefix(GRAPH_MODEL_PREFIX).map(str::to_string) else {
        return Ok(None);
    };
    let stored = state
        .db
        .with_read_conn(move |conn| store::get(conn, &id))
        .await?;
    Ok(match &stored {
        Some(stored) => runnable(state, stored).await,
        None => None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum GraphState {
    Ready,
    /// Never approved.
    Draft,
    /// Approved for another ComfyUI address than the one of now.
    AddressChanged,
}

/// A saved workflow, as a list shows it.
#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct GraphSummary {
    pub id: String,
    /// What `media_generate` takes as `model`.
    pub model: String,
    pub name: String,
    pub description: String,
    pub needs: String,
    pub state: GraphState,
    /// A change waits for a person's approval; the approved version still runs.
    pub has_draft: bool,
    pub address: String,
    pub inputs: Vec<GraphInput>,
    pub outputs: Vec<GraphOutput>,
    pub updated_at: String,
    /// Absent: the version that runs never succeeded here.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_success: Option<GraphSuccess>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct GraphDetail {
    pub summary: GraphSummary,
    /// The version that runs.
    pub approved: Option<SavedGraph>,
    /// The one that waits.
    pub draft: Option<SavedGraph>,
    pub draft_by: Option<String>,
    /// What an approval is asked for: the draft, or the approved version at its new address.
    pub digest: String,
}

fn sees_draft(caller: &Caller, stored: &StoredGraph, own_project: Option<&str>) -> bool {
    caller.is_owner()
        || stored
            .discussion_id
            .as_deref()
            .is_some_and(|room| caller.is_in_discussion(room))
        || (stored.project_id.is_some() && stored.project_id.as_deref() == own_project)
}

/// What this caller may know of it: a draft nobody approved belongs to its space.
async fn detail(
    state: &AppState,
    caller: &Caller,
    mut stored: StoredGraph,
    own_project: Option<&str>,
) -> Option<GraphDetail> {
    if !sees_draft(caller, &stored, own_project) {
        stored.draft = None;
        stored.draft_by = None;
    }
    let runs = runnable(state, &stored).await;
    let last_success = match &runs {
        Some(runs) => {
            let model = format!("{GRAPH_MODEL_PREFIX}{}", stored.id);
            let digest = runs.digest.clone();
            state
                .db
                .with_read_conn(move |conn| {
                    crate::db::media_jobs::last_graph_success(conn, &model, &digest)
                })
                .await
                .unwrap_or_else(|error| {
                    tracing::warn!("the last run of a saved workflow could not be read: {error}");
                    None
                })
        }
        None => None,
    };
    let state_now = match (&runs, &stored.approved) {
        (Some(_), _) => GraphState::Ready,
        (None, Some(_)) => GraphState::AddressChanged,
        (None, None) => GraphState::Draft,
    };
    let shown = stored.approved.as_ref().or(stored.draft.as_ref())?;
    let waiting = stored.draft.as_ref().unwrap_or(shown);
    let digest = graphs::digest(&waiting.definition, &address(state, waiting).await);
    Some(GraphDetail {
        summary: GraphSummary {
            model: format!("{GRAPH_MODEL_PREFIX}{}", stored.id),
            id: stored.id,
            name: shown.name.clone(),
            description: shown.description.clone(),
            needs: shown.needs.clone(),
            state: state_now,
            has_draft: stored.draft.is_some(),
            address: address(state, shown).await,
            inputs: shown.definition.inputs.clone(),
            outputs: shown.definition.outputs.clone(),
            updated_at: stored.updated_at,
            last_success,
        },
        approved: stored.approved,
        draft: stored.draft,
        draft_by: stored.draft_by,
        digest,
    })
}

async fn own_project(state: &AppState, caller: &Caller) -> anyhow::Result<Option<String>> {
    let caller = caller.clone();
    state
        .db
        .with_read_conn(move |conn| caller.space(conn, None))
        .await
}

pub async fn known(state: &AppState, caller: &Caller) -> anyhow::Result<Vec<GraphSummary>> {
    let own = own_project(state, caller).await?;
    let mut seen = Vec::new();
    for stored in state.db.with_read_conn(store::list).await? {
        let detail = detail(state, caller, stored, own.as_deref()).await;
        seen.extend(detail.map(|detail| detail.summary));
    }
    Ok(seen)
}

/// Those anyone may run.
pub async fn ready(state: &AppState) -> anyhow::Result<Vec<GraphSummary>> {
    let known = known(state, &Caller::person()).await?;
    let ready = |saved: &GraphSummary| saved.state == GraphState::Ready;
    Ok(known.into_iter().filter(ready).collect())
}

pub async fn list(State(state): State<AppState>, caller: Caller) -> Answer<Vec<GraphSummary>> {
    match known(&state, &caller).await {
        Ok(seen) => Json(ApiResponse::ok(seen)),
        Err(error) => unread(error),
    }
}

async fn one(state: &AppState, caller: &Caller, id: &str) -> Result<GraphDetail, String> {
    let lookup = id.to_string();
    let read = async {
        let own = own_project(state, caller).await?;
        let stored = state
            .db
            .with_read_conn(move |conn| store::get(conn, &lookup))
            .await?;
        anyhow::Ok(match stored {
            Some(stored) => detail(state, caller, stored, own.as_deref()).await,
            None => None,
        })
    };
    read.await
        .map_err(|error| format!("the saved workflows could not be read: {error}"))?
        .ok_or_else(|| format!("unknown workflow: {id}"))
}

pub async fn read(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> Answer<GraphDetail> {
    match one(&state, &caller, &id).await {
        Ok(detail) => Json(ApiResponse::ok(detail)),
        Err(message) => refuse(message),
    }
}

/// What is left out keeps its value on a saved workflow; on a new one, Kronn proposes the
/// inputs and outputs it reads in the graph.
#[derive(Debug, Default, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export, optional_fields)]
pub struct SaveGraph {
    /// Absent: a new one.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub needs: Option<String>,
    #[serde(default)]
    #[ts(type = "Record<string, unknown>")]
    pub graph: Option<Value>,
    /// Instead of `graph`: a run ComfyUI still has in its history.
    #[serde(default)]
    pub prompt_id: Option<String>,
    #[serde(default)]
    pub inputs: Option<Vec<GraphInput>>,
    #[serde(default)]
    pub outputs: Option<Vec<GraphOutput>>,
    /// Empty: the ComfyUI of the settings.
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u32>,
}

/// The whole version a save asks for.
async fn completed(
    state: &AppState,
    caller: &Caller,
    asked: SaveGraph,
) -> Result<SavedGraph, String> {
    let before = match asked.id.as_deref() {
        Some(id) => {
            let detail = one(state, caller, id).await?;
            detail.draft.or(detail.approved)
        }
        None => None,
    };
    let endpoint = match asked.endpoint {
        Some(endpoint) => Some(endpoint),
        None => before.as_ref().and_then(|b| b.definition.endpoint.clone()),
    }
    .map(|endpoint| endpoint.trim().trim_end_matches('/').to_string())
    .filter(|endpoint| !endpoint.is_empty());
    let graph = match (asked.graph, asked.prompt_id) {
        (Some(graph), _) => Some(graph),
        (None, Some(run)) => {
            let address = readable(state, caller, endpoint.as_deref()).await?;
            Some(past_graph(&address, &run).await?)
        }
        (None, None) => before.as_ref().map(|b| b.definition.graph.clone()),
    }
    .ok_or("give the `graph`, in ComfyUI's API format, or the `prompt_id` of a run")?;
    graphs::nodes_of(&graph)?;
    let mut inputs = asked.inputs;
    let mut outputs = asked.outputs;
    if let Some(before) = &before {
        inputs = inputs.or_else(|| Some(before.definition.inputs.clone()));
        outputs = outputs.or_else(|| Some(before.definition.outputs.clone()));
    }
    let (inputs, outputs) = match (inputs, outputs) {
        (Some(inputs), Some(outputs)) => (inputs, outputs),
        (inputs, outputs) => {
            let read = async {
                let address = readable(state, caller, endpoint.as_deref()).await?;
                fetch(&address, "/object_info").await
            };
            let object_info = read
                .await
                .map_err(|problem| format!("give `inputs` and `outputs`: {problem}"))?;
            let proposed = graphs::suggest(&graph, &object_info);
            (inputs.unwrap_or(proposed.0), outputs.unwrap_or(proposed.1))
        }
    };
    let words = |asked: Option<String>, kept: fn(&SavedGraph) -> &String| {
        let text = asked.or_else(|| before.as_ref().map(|b| kept(b).clone()));
        text.unwrap_or_default().trim().to_string()
    };
    Ok(SavedGraph {
        name: words(asked.name, |b| &b.name),
        description: words(asked.description, |b| &b.description),
        needs: words(asked.needs, |b| &b.needs),
        definition: GraphDefinition {
            endpoint,
            graph,
            inputs,
            outputs,
            timeout_secs: asked
                .timeout_secs
                .or(before.as_ref().map(|b| b.definition.timeout_secs))
                .unwrap_or(DEFAULT_TIMEOUT_SECS),
        },
    })
}

/// The id of a new workflow, readable by whoever names it.
fn id_from(name: &str, taken: &[StoredGraph]) -> String {
    let mut id = String::new();
    // Decomposed: « é » leaves its « e », and its accent is dropped.
    for letter in name.to_lowercase().nfd() {
        match letter {
            'a'..='z' | '0'..='9' => id.push(letter),
            _ if is_combining_mark(letter) => {}
            _ if id.ends_with('-') || id.is_empty() => {}
            _ => id.push('-'),
        }
    }
    let id: String = id.trim_end_matches('-').chars().take(40).collect();
    let id = match id.trim_end_matches('-') {
        "" => "workflow",
        id => id,
    };
    let free = |id: &str| !taken.iter().any(|other| other.id == id);
    if free(id) {
        return id.to_string();
    }
    (2..)
        .map(|n| format!("{id}-{n}"))
        .find(|id| free(id))
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string())
}

pub async fn save(
    State(state): State<AppState>,
    caller: Caller,
    Json(asked): Json<SaveGraph>,
) -> Answer<GraphDetail> {
    let id = asked.id.clone();
    let version = match completed(&state, &caller, asked).await {
        Ok(version) => version,
        Err(message) => return refuse(message),
    };
    for (text, limit, what) in [
        (&version.name, 80, "the name"),
        (&version.description, 1000, "the description"),
        (&version.needs, 1000, "what it needs"),
    ] {
        if text.chars().count() > limit {
            return refuse(format!("{what} takes at most {limit} characters"));
        }
    }
    if version.name.is_empty() {
        return refuse("a workflow needs a name");
    }
    if let Err(message) = graphs::validate(&version.definition) {
        return refuse(message);
    }
    let digest = graphs::digest(&version.definition, &address(&state, &version).await);
    let own = match own_project(&state, &caller).await {
        Ok(own) => own,
        Err(error) => return unread(error),
    };
    let origin = Origin {
        project_id: own.clone(),
        discussion_id: caller.discussion(),
        by: caller.name(),
    };
    let by = caller.clone();
    let saved = state
        .db
        .with_conn(move |conn| {
            let write = conn.unchecked_transaction()?;
            let known = store::list(&write)?;
            let id = match id {
                None => id_from(&version.name, &known),
                Some(id) => {
                    let Some(stored) = known.iter().find(|stored| stored.id == id) else {
                        return Ok(Err(format!("unknown workflow: {id}")));
                    };
                    let sees = sees_draft(&by, stored, own.as_deref());
                    if stored.draft.is_some() && !sees {
                        // Said the same way whether the draft is alone or beside a version.
                        return Ok(Err(match stored.approved {
                            Some(_) => format!("another change of {id} waits for approval"),
                            None => format!("unknown workflow: {id}"),
                        }));
                    }
                    id
                }
            };
            // Its name or its notes only: what runs does not change.
            let only_words = by.is_owner() && store::describe(&write, &id, &version, &digest)?;
            if !only_words {
                store::save_draft(&write, &id, &version, &origin, Utc::now())?;
            }
            write.commit()?;
            Ok(Ok(id))
        })
        .await;
    match saved {
        // Whoever wrote it sees what it wrote, even with no discussion nor project.
        Ok(Ok(id)) => read(State(state), Caller::person(), Path(id)).await,
        Ok(Err(message)) => refuse(message),
        Err(error) => refuse(format!("the workflow was not saved: {error}")),
    }
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct ApproveGraph {
    /// Of the version the person read.
    pub digest: String,
}

pub async fn approve(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Json(asked): Json<ApproveGraph>,
) -> Answer<GraphDetail> {
    if caller.is_agent() {
        return refuse("only a person approves a workflow");
    }
    let detail = match one(&state, &caller, &id).await {
        Ok(detail) => detail,
        Err(message) => return refuse(message),
    };
    let changed = "this workflow changed since it was shown: read it again before approving it";
    if detail.digest != asked.digest {
        return refuse(changed);
    }
    let Some(version) = detail.draft.or(detail.approved) else {
        return refuse(changed);
    };
    // One that comes from a backup was not checked when it was saved.
    if let Err(message) = graphs::validate(&version.definition) {
        return refuse(message);
    }
    let lookup = id.clone();
    let approved = state
        .db
        .with_conn(move |conn| store::approve(conn, &lookup, &version, &asked.digest, Utc::now()))
        .await;
    match approved {
        Ok(true) => read(State(state), caller, Path(id)).await,
        Ok(false) => refuse(changed),
        Err(error) => refuse(format!("the approval was not saved: {error}")),
    }
}

#[derive(Debug, Deserialize)]
pub struct DeleteQuery {
    /// Only the change that waits; the approved version stays.
    #[serde(default)]
    pub draft: bool,
}

pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    Query(asked): Query<DeleteQuery>,
) -> Answer<bool> {
    if caller.is_agent() {
        return refuse("only a person deletes a workflow");
    }
    let deleted = state
        .db
        .with_conn(move |conn| match asked.draft {
            true => store::drop_draft(conn, &id),
            false => store::delete(conn, &id),
        })
        .await;
    match deleted {
        Ok(deleted) => Json(ApiResponse::ok(deleted)),
        Err(error) => refuse(format!("the workflow was not deleted: {error}")),
    }
}

/// The server a caller may have Kronn read. A person names any; an agent only one a person
/// already accepted, so that a draft cannot make Kronn call an address of its choice.
async fn readable(
    state: &AppState,
    caller: &Caller,
    endpoint: Option<&str>,
) -> Result<String, String> {
    let configured = super::comfyui::base_url(&state.config.read().await.comfyui);
    let Some(asked) = endpoint
        .map(|endpoint| endpoint.trim().trim_end_matches('/'))
        .filter(|endpoint| !endpoint.is_empty() && *endpoint != configured)
    else {
        return Ok(configured);
    };
    let web = reqwest::Url::parse(asked)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host_str().is_some());
    if !web {
        return Err("the address is http:// or https://".into());
    }
    if caller.is_owner() {
        return Ok(asked.to_string());
    }
    let stored = state
        .db
        .with_read_conn(store::list)
        .await
        .map_err(|error| error.to_string())?;
    for stored in &stored {
        if runnable(state, stored)
            .await
            .is_some_and(|approved| approved.address == asked)
        {
            return Ok(asked.to_string());
        }
    }
    Err(format!(
        "nobody approved a workflow at {asked} yet, so Kronn reads nothing there: call \
         media_workflow_save with this `endpoint`, the `graph` itself, its `inputs` and its \
         `outputs`; a person checks the address when approving it"
    ))
}

async fn fetch(base: &str, path: &str) -> Result<Value, String> {
    let gone = |error: reqwest::Error| {
        format!("ComfyUI does not answer at {base}: {}", error.without_url())
    };
    let client = reqwest::Client::builder()
        .timeout(READ_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .build()
        .map_err(gone)?;
    let mut answer = client
        .get(format!("{base}{path}"))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(gone)?;
    let mut body = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(gone)? {
        if body.len() + chunk.len() > MAX_ANSWER {
            return Err(format!("the answer of {base} is too large to be read"));
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| format!("{base} does not answer as ComfyUI does"))
}

#[derive(Debug, Deserialize, TS)]
#[ts(export)]
pub struct InspectGraph {
    /// A graph in ComfyUI's API format.
    #[serde(default)]
    #[ts(optional, type = "Record<string, unknown>")]
    pub graph: Option<Value>,
    /// Or a run ComfyUI still has in its history.
    #[serde(default)]
    #[ts(optional)]
    pub prompt_id: Option<String>,
    /// Or a saved one, checked again.
    #[serde(default)]
    #[ts(optional)]
    pub id: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub endpoint: Option<String>,
}

#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct InspectedGraph {
    #[ts(type = "Record<string, unknown>")]
    pub graph: Value,
    pub address: String,
    /// What it seems to take and make, to correct before saving.
    pub inputs: Vec<GraphInput>,
    pub outputs: Vec<GraphOutput>,
    pub missing: Vec<GraphMissing>,
    /// Why the server could not be asked; `missing` then says nothing.
    #[ts(optional)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unreachable: Option<String>,
}

/// Reads a graph without saving it: its inputs and outputs, and what the server lacks.
pub async fn inspect(
    State(state): State<AppState>,
    caller: Caller,
    Json(asked): Json<InspectGraph>,
) -> Answer<InspectedGraph> {
    let mut endpoint = asked.endpoint;
    let mut declared = None;
    let mut graph = asked.graph;
    if let Some(id) = asked.id.as_deref() {
        let detail = match one(&state, &caller, id).await {
            Ok(detail) => detail,
            Err(message) => return refuse(message),
        };
        let version = detail.draft.or(detail.approved);
        declared = version.map(|version| version.definition);
        if let Some(definition) = &declared {
            endpoint = endpoint.or_else(|| definition.endpoint.clone());
            graph = Some(definition.graph.clone());
        }
    }
    let address = match readable(&state, &caller, endpoint.as_deref()).await {
        Ok(address) => address,
        Err(message) => return refuse(message),
    };
    let graph = match (graph, asked.prompt_id) {
        (Some(graph), _) => graph,
        (None, Some(run)) => match past_graph(&address, &run).await {
            Ok(graph) => graph,
            Err(message) => return refuse(message),
        },
        (None, None) => return refuse("give a `graph`, a `prompt_id` or an `id`"),
    };
    if graph.to_string().len() > graphs::MAX_GRAPH_BYTES {
        return refuse("this graph is too large");
    }
    if let Err(message) = graphs::nodes_of(&graph) {
        return refuse(message);
    }
    let (object_info, unreachable) = match fetch(&address, "/object_info").await {
        Ok(object_info) => (object_info, None),
        Err(message) => (Value::Null, Some(message)),
    };
    let (inputs, outputs) = match &declared {
        Some(definition) => (definition.inputs.clone(), definition.outputs.clone()),
        None => graphs::suggest(&graph, &object_info),
    };
    let missing = match unreachable {
        Some(_) => Vec::new(),
        None => graphs::missing(&graph, &inputs, &object_info),
    };
    Json(ApiResponse::ok(InspectedGraph {
        graph,
        address,
        inputs,
        outputs,
        missing,
        unreachable,
    }))
}

/// The graph of a run ComfyUI still has in its history.
async fn past_graph(address: &str, run: &str) -> Result<Value, String> {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    if !(8..=64).contains(&run.len()) || !run.bytes().all(plain) {
        return Err("this is not the id of a ComfyUI run".into());
    }
    let history = fetch(address, &format!("/history/{run}")).await?;
    graph_of_run(&history[run])
        .cloned()
        .ok_or_else(|| "ComfyUI no longer has this run in its history".into())
}

/// The graph a history entry ran: `[number, id, graph, …]`.
fn graph_of_run(entry: &Value) -> Option<&Value> {
    Some(&entry["prompt"][2]).filter(|graph| graph.is_object())
}

#[derive(Debug, Deserialize)]
pub struct HistoryQuery {
    pub endpoint: Option<String>,
}

/// One run ComfyUI remembers.
#[derive(Debug, Serialize, TS)]
#[ts(export)]
pub struct GraphPastRun {
    pub prompt_id: String,
    pub nodes: usize,
    /// The kinds of the nodes that made its files.
    pub made_by: Vec<String>,
    pub succeeded: bool,
    #[ts(type = "number | null")]
    pub at_ms: Option<u64>,
}

/// The last runs, to take a graph from. A person's: they come from every project.
pub async fn history(
    State(state): State<AppState>,
    caller: Caller,
    Query(asked): Query<HistoryQuery>,
) -> Answer<Vec<GraphPastRun>> {
    if !caller.is_owner() {
        return refuse(
            "the history of ComfyUI holds the runs of every project: pass the `graph`, or the \
             `prompt_id` of a run you made",
        );
    }
    let address = match readable(&state, &caller, asked.endpoint.as_deref()).await {
        Ok(address) => address,
        Err(message) => return refuse(message),
    };
    let history = match fetch(&address, &format!("/history?max_items={RECENT}")).await {
        Ok(history) => history,
        Err(message) => return refuse(message),
    };
    let mut runs: Vec<GraphPastRun> = history
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, entry)| {
            let graph = graph_of_run(entry)?.as_object()?;
            let made_by = entry["outputs"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(node, _)| graph.get(node)?["class_type"].as_str())
                .map(str::to_string)
                .collect();
            let at_ms = entry["status"]["messages"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|message| message[1]["timestamp"].as_u64())
                .max();
            Some(GraphPastRun {
                prompt_id: id.clone(),
                nodes: graph.len(),
                made_by,
                succeeded: entry["status"]["status_str"] == "success",
                at_ms,
            })
        })
        .collect();
    runs.sort_by_key(|run| std::cmp::Reverse(run.at_ms));
    Json(ApiResponse::ok(runs))
}

/// A launch of a saved workflow, checked before anything is written.
pub(super) struct GraphLaunch {
    pub prepared: Prepared,
    pub modality: MediaModality,
    /// What the discussion shows.
    pub prompt: String,
}

pub(super) async fn prepare(
    state: &AppState,
    caller: &Caller,
    req: &GenerateMediaRequest,
    model: &str,
) -> Result<GraphLaunch, String> {
    let unread = |error: anyhow::Error| format!("the saved workflows could not be read: {error}");
    let Some(approved) = approved(state, model).await.map_err(unread)? else {
        return Err(cannot_run(state, caller, model).await);
    };
    let extra = [
        (req.duration_secs.is_some(), "duration_secs"),
        (req.resolution.is_some(), "resolution"),
        (req.aspect_ratio.is_some(), "aspect_ratio"),
        (req.generate_audio.is_some(), "generate_audio"),
        (req.transparent_background, "transparent_background"),
        (req.negative_prompt.is_some(), "negative_prompt"),
        (req.seamless, "seamless"),
    ];
    let definition = &approved.version.definition;
    if let Some((_, option)) = extra.iter().find(|(given, _)| *given) {
        return Err(format!(
            "a saved workflow has its own settings, not `{option}`: use `inputs`; it takes {}",
            graphs::described(&definition.inputs)
        ));
    }
    let asked = graphs::Asked {
        inputs: req.inputs.clone().unwrap_or_default(),
        prompt: Some(req.prompt.trim().to_string()).filter(|text| !text.is_empty()),
        seed: req.seed,
        images: req
            .reference_asset_id
            .iter()
            .chain(req.reference_asset_ids.iter().flatten())
            .cloned()
            .collect(),
        outputs: req.outputs.clone().unwrap_or_default(),
    };
    let (mut inputs, outputs) = graphs::resolve(definition, &asked)?;
    let mut sources = BTreeMap::new();
    for input in &definition.inputs {
        let named = inputs.get(&input.name).and_then(Value::as_str);
        if let (GraphInputKind::Image, Some(named)) = (input.kind, named) {
            let discussion = req
                .discussion_id
                .as_deref()
                .ok_or("a source picture needs the discussion it belongs to")?;
            let file = super::media::source_picture(state, discussion, named)
                .await
                .map_err(|problem| format!("« {} »: {problem}", input.name))?;
            inputs.insert(input.name.clone(), Value::from(file.id.as_str()));
            sources.insert(file.id.clone(), file.original_size);
        }
    }
    super::media::within_source_size(sources.values().sum())?;
    // Said now, with the node and the value: ComfyUI would refuse it later, or stop midway.
    let object_info =
        fetch(&approved.address, "/object_info")
            .await
            .map_err(|gone| match approved.version.needs.as_str() {
                "" => gone,
                needs => format!("{gone}. What this workflow needs: {needs}"),
            })?;
    let run = GraphRun {
        digest: approved.digest,
        address: approved.address,
        timeout_secs: definition.timeout_secs,
        inputs,
        outputs,
    };
    let lacks = graphs::missing_for(definition, &run, &object_info)?;
    if !lacks.is_empty() {
        let shown: Vec<String> = lacks.iter().take(8).map(graphs::said).collect();
        return Err(format!(
            "this ComfyUI lacks what the workflow uses: {}",
            shown.join("; ")
        ));
    }
    let text = definition
        .inputs
        .iter()
        .find(|input| input.kind == GraphInputKind::Text)
        .and_then(|input| run.inputs[&input.name].as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty());
    let prompt = text.unwrap_or(&approved.version.name).to_string();
    let modality = run
        .outputs
        .first()
        .map(|output| output.kind)
        .ok_or("no output is asked")?;
    let connection = super::comfyui::local_source(&state.config.read().await.comfyui);
    Ok(GraphLaunch {
        prepared: Prepared {
            connection,
            model: model.to_string(),
            budget: Duration::from_secs(u64::from(run.timeout_secs)),
            params: MediaParams {
                model: Some(model.to_string()),
                seed: req.seed,
                reference_mode: (!sources.is_empty()).then_some(MediaReferenceMode::Reference),
                reference_asset_ids: sources.into_keys().collect(),
                graph: Some(run),
                ..MediaParams::default()
            },
        },
        modality,
        prompt,
    })
}

/// Why `model` does not run, with the saved workflows that do.
async fn cannot_run(state: &AppState, caller: &Caller, model: &str) -> String {
    let id = model.strip_prefix(GRAPH_MODEL_PREFIX).unwrap_or(model);
    let stored = state
        .db
        .with_read_conn(store::list)
        .await
        .unwrap_or_default();
    let own = own_project(state, caller).await.unwrap_or_default();
    let mut ready = Vec::new();
    let mut reason = format!("no approved workflow is named {model}");
    for stored in &stored {
        if runnable(state, stored).await.is_some() {
            ready.push(format!("{GRAPH_MODEL_PREFIX}{}", stored.id));
        } else if stored.id == id
            && (stored.approved.is_some() || sees_draft(caller, stored, own.as_deref()))
        {
            let waits = match stored.approved.is_some() {
                true => "the ComfyUI address of {} changed since a person approved it",
                false => "{} is saved, but still a draft",
            };
            reason = format!(
                "{}: ask the user to read and approve it in Settings › Agents and models, \
                 ComfyUI card",
                waits.replace("{}", model)
            );
        }
    }
    match ready.is_empty() {
        true => format!("{reason}. None is ready to run"),
        false => format!("{reason}. Ready to run: {}", ready.join(", ")),
    }
}

/// For an agent, a graph weighs tens of thousands of tokens it rarely needs.
fn without_graphs(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            if let Some(nodes) = fields
                .get("graph")
                .and_then(Value::as_object)
                .map(|g| g.len())
            {
                fields.insert(
                    "graph".into(),
                    format!("{nodes} nodes; `full: true` shows them").into(),
                );
            }
            fields.values_mut().for_each(without_graphs);
        }
        Value::Array(items) => items.iter_mut().for_each(without_graphs),
        _ => {}
    }
}

/// Inputs and outputs once: those of the versions shown, not of the summary too. A save
/// that wrote a draft answers without the approved version it left alone.
fn said_once(detail: &mut Value, saved: bool) {
    let shown = !detail["draft"].is_null() || !detail["approved"].is_null();
    let Some(fields) = detail.as_object_mut() else {
        return;
    };
    if saved && fields.get("draft").is_some_and(|draft| !draft.is_null()) {
        fields.remove("approved");
    }
    if let (true, Some(summary)) = (shown, fields.get_mut("summary")) {
        if let Some(summary) = summary.as_object_mut() {
            summary.remove("inputs");
            summary.remove("outputs");
        }
    }
}

/// `media_workflow_get` and `media_workflow_save` for a native agent: the routes the
/// command-line agents call, with its own reach.
pub async fn native_tool(
    state: &AppState,
    caller: Caller,
    name: &str,
    mut arguments: Value,
) -> Result<Value, String> {
    let full = arguments
        .as_object_mut()
        .and_then(|given| given.remove("full"))
        .is_some_and(|full| full == true);
    fn data<T: Serialize>(answer: Answer<T>) -> Result<Value, String> {
        match (answer.0.data, answer.0.error) {
            (Some(data), _) => serde_json::to_value(data).map_err(|error| error.to_string()),
            (None, error) => Err(error.unwrap_or_else(|| "nothing was answered".into())),
        }
    }
    let state = State(state.clone());
    let mut answer = if name == "media_workflow_save" {
        let asked = serde_json::from_value(arguments).map_err(|error| error.to_string())?;
        let mut written = data(save(state, caller, Json(asked)).await)?;
        said_once(&mut written, true);
        written
    } else {
        let asked: InspectGraph =
            serde_json::from_value(arguments).map_err(|error| error.to_string())?;
        match (&asked.id, &asked.graph, &asked.prompt_id) {
            (None, None, None) => data(list(state, caller).await)?,
            (Some(id), None, None) => {
                let path = Path(id.clone());
                let mut detail = data(read(state.clone(), caller.clone(), path).await)?;
                // What the server lacks; a draft for an address nobody accepted is not read.
                detail["check"] = match data(inspect(state, caller, Json(asked)).await) {
                    Ok(check) => serde_json::json!({
                        "missing": check["missing"], "unreachable": check["unreachable"],
                    }),
                    Err(message) => serde_json::json!({ "not_checked": message }),
                };
                said_once(&mut detail, false);
                detail
            }
            _ => data(inspect(state, caller, Json(asked)).await)?,
        }
    };
    if !full {
        without_graphs(&mut answer);
    }
    Ok(answer)
}

#[cfg(test)]
mod tests {
    use super::said_once;
    use serde_json::json;

    #[test]
    fn a_version_is_shown_once_and_never_lost() {
        let version = json!({"definition": {"inputs": ["text"]}});
        let summary = json!({"id": "mesh", "inputs": ["text"], "outputs": []});
        let mut both = json!({"summary": summary, "approved": version, "draft": version});
        let mut words = json!({"summary": summary, "approved": version, "draft": null});
        let mut read = both.clone();
        said_once(&mut read, false);
        assert_eq!(read["approved"], version);
        said_once(&mut both, true);
        assert_eq!(both, json!({"summary": {"id": "mesh"}, "draft": version}));
        // Only its notes changed: the approved version is all there is to show.
        said_once(&mut words, true);
        assert_eq!(words["approved"], version);
    }
}
