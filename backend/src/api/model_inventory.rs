//! Every model this Kronn can reach, in one list an agent can filter (KT-1679):
//! CLI agents, named connections, local Ollama and ComfyUI.
//!
//! One row per (source, model): two sources with the same model name stay two
//! rows. A value the source does not give is `unknown`, never a guess.

use std::collections::{BTreeMap, HashMap};

use axum::extract::{Query, State};
use axum::Json;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::core::model_catalog::{
    refresh_if_stale, refresh_ollama_catalog_at, AgentStart, CAPABILITY_NO_TOOLS, CAPABILITY_TOOLS,
    LIVE_CATALOG_TTL,
};
use crate::db::{external_api_connections, model_catalog as store};
use crate::models::{
    AgentType, ApiErrorCode, ApiResponse, CatalogModelEntry, ExternalApiConnection, MediaModality,
    ModelAvailability, ModelCostHint, ModelTier, WorkerConnectivity, WorkerConnectivityState,
};
use crate::AppState;

#[path = "model_inventory_media.rs"]
mod media_facts;

const UNKNOWN: &str = "unknown";
const DEFAULT_LIMIT: usize = 10;
const MAX_LIMIT: usize = 200;
/// A silent CLI or server holds the reader no longer than this.
const REFRESH_BUDGET: std::time::Duration = std::time::Duration::from_secs(60);
/// Kronn refreshes a list when a launch needs it: the ten minutes it trusts one
/// for would call every idle source old.
const OLD_LIST: chrono::TimeDelta = chrono::TimeDelta::days(1);
/// What a model can be asked for. `agentic` is a model that calls tools.
pub const MODEL_TYPES: [&str; 7] = [
    "chat", "agentic", "vision", "decision", "image", "video", "file",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelState {
    /// It answered a real call; `last_answered_at` says when.
    Answered,
    /// Nothing blocks it, and no real answer is known.
    Untried,
    /// It cannot run now; `reason` says why.
    Blocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelLocation {
    Local,
    Remote,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelRow {
    pub source: String,
    /// `agent:<slug>`, `http:<connection id>` or `comfyui`.
    pub target: String,
    pub model: String,
    /// Words of [`MODEL_TYPES`], or `unknown` alone.
    pub types: Vec<String>,
    /// The source lists names only and Kronn takes them for chat models.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub types_assumed: bool,
    /// Whether the model calls tools: `None` when the source does not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_use: Option<bool>,
    pub location: ModelLocation,
    pub cost: ModelCostHint,
    pub state: ModelState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// When Kronn calls the model again, after its provider refused a turn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_until: Option<DateTime<Utc>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_answered_at: Option<DateTime<Utc>>,
    /// What the owner chose this model for in Kronn: a tier, `decision`,
    /// `image`, `video`. A choice, not a limit of the model.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reasoning_modes: Vec<String>,
    /// ComfyUI: the workflow Kronn runs the file with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workflow: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub privacy_note: Option<String>,
    /// Only with `type: image` or `type: video`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<media_facts::MediaFacts>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelQuery {
    /// One of [`MODEL_TYPES`].
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub free: Option<bool>,
    pub local: Option<bool>,
    /// Only models that answered a real call and are not blocked.
    pub usable: Option<bool>,
    /// Words of the source or the model name.
    pub query: Option<String>,
    pub limit: Option<usize>,
    /// Rows to skip: the next page.
    pub offset: Option<usize>,
    /// Read first the lists older than [`LIVE_CATALOG_TTL`].
    pub refresh: Option<bool>,
}

/// What one source offers, in one line.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SourceSummary {
    pub source: String,
    pub models: usize,
    pub answered: usize,
    pub blocked: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ModelInventory {
    /// Rows that match, shown or not.
    pub total: usize,
    pub shown: usize,
    pub models: Vec<ModelRow>,
    /// By target, only when nothing was asked: the map to filter from.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub sources: BTreeMap<String, SourceSummary>,
    /// Rows a filter left out only because their source does not say.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub left_out_unknown: BTreeMap<&'static str, usize>,
    /// Sources whose list is over a day old or whose last refresh failed.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub old_model_lists: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_model_lists_note: Option<&'static str>,
    /// One dated problem per HTTP target, even when usable=true hides all its models.
    /// Only `unreachable` blocks them: `unverified` means no answer in time.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub connection_problems: BTreeMap<String, WorkerConnectivity>,
    /// Sources that cannot be read at all now.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub unread_sources: BTreeMap<String, String>,
    /// The refresh asked for ran out of time: some lists are as they were.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub refresh_incomplete: bool,
}

/// One source of models: what is true for all of its rows.
struct Source<'a> {
    label: String,
    location: ModelLocation,
    /// A CLI agent gives its model tools, whatever the listing says.
    runs_tools: bool,
    /// Its listing says what each model is for. Without that, a listed model
    /// is stored as `chat` and nothing more.
    declares_types: bool,
    /// Why none of its models can run.
    blocked: Option<&'static str>,
    /// Refused turns Kronn waits after: the model, or `None` for the whole
    /// account, with the reason and the end.
    pauses: Vec<Pause>,
    /// `(role, model)` the owner chose.
    roles: Vec<(&'static str, String)>,
    answered: &'a HashMap<(String, String), DateTime<Utc>>,
    /// The agent family its discussion answers are stored under, when it names
    /// this source alone (`Custom` covers several connections).
    answers_as: Option<String>,
}

type Pause = (Option<String>, String, DateTime<Utc>);

/// The pauses of an agent, or of a connection whatever agent carries its turns.
fn pauses(
    cooldowns: &[crate::core::agent_fallback::Cooldown],
    agent: Option<&AgentType>,
    connection_id: Option<&str>,
) -> Vec<Pause> {
    let account = connection_id.map(external_api_connections::cooldown_scope);
    cooldowns
        .iter()
        .filter_map(|cooldown| {
            let model = if account.as_ref() == Some(&cooldown.model) {
                None
            } else if cooldown.model.starts_with("connection:") || agent != Some(&cooldown.agent) {
                return None;
            } else {
                Some(cooldown.model.clone()).filter(|model| !model.is_empty())
            };
            Some((model, cooldown.reason.clone(), cooldown.until))
        })
        .collect()
}

fn word<T: Serialize>(value: T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(word)) => word,
        _ => UNKNOWN.into(),
    }
}

fn row(source: &Source<'_>, entry: &CatalogModelEntry) -> ModelRow {
    let has = |word: &str| entry.capabilities.iter().any(|known| known == word);
    let tool_use = if source.runs_tools || has(CAPABILITY_TOOLS) {
        Some(true)
    } else if has(CAPABILITY_NO_TOOLS) || (!entry.capabilities.is_empty() && !has("chat")) {
        Some(false)
    } else {
        None
    };
    let mut types: Vec<String> = MODEL_TYPES
        .into_iter()
        .filter(|kind| match *kind {
            "agentic" => tool_use == Some(true),
            "chat" => has("chat") || source.runs_tools,
            kind => has(kind),
        })
        .map(str::to_string)
        .collect();
    if types.is_empty() {
        types.push(UNKNOWN.into());
    }
    // Ollama runs its `cloud` models on its own servers, not here.
    let location = if source.location == ModelLocation::Local && entry.model_id.ends_with("cloud") {
        ModelLocation::Remote
    } else {
        source.location
    };
    let chosen = entry
        .cost_hint
        .filter(|cost| *cost != ModelCostHint::Unknown);
    let cost = chosen.or(entry.listed_cost).unwrap_or(match location {
        ModelLocation::Local => ModelCostHint::Free,
        _ => ModelCostHint::Unknown,
    });
    let in_discussion = source.answers_as.as_ref().and_then(|family| {
        source
            .answered
            .get(&(family.clone(), entry.model_id.clone()))
            .copied()
    });
    let last_answered_at = entry.last_answered_at.max(in_discussion);
    let mut reason = source.blocked.map(str::to_string).or_else(|| {
        (entry.availability == ModelAvailability::Unavailable)
            .then(|| entry.unavailable_reason.map_or("unavailable".into(), word))
    });
    let mut blocked_until = None;
    if reason.is_none() {
        let pause = source
            .pauses
            .iter()
            .filter(|(model, ..)| model.as_ref().is_none_or(|name| *name == entry.model_id))
            .max_by_key(|(_, _, until)| *until);
        if let Some((_, why, until)) = pause {
            reason = Some(why.clone());
            blocked_until = Some(*until);
        }
    }
    let mut roles: Vec<String> = Vec::new();
    for (role, _) in source
        .roles
        .iter()
        .filter(|(_, model)| *model == entry.model_id)
    {
        if !roles.iter().any(|known| known == role) {
            roles.push((*role).into());
        }
    }
    ModelRow {
        source: source.label.clone(),
        target: entry.runtime_target_id.clone(),
        model: entry.model_id.clone(),
        types,
        types_assumed: !source.declares_types && entry.capabilities == ["chat"],
        tool_use,
        location,
        cost,
        state: match (&reason, last_answered_at) {
            (Some(_), _) => ModelState::Blocked,
            (None, Some(_)) => ModelState::Answered,
            (None, None) => ModelState::Untried,
        },
        reason,
        blocked_until,
        last_answered_at,
        roles,
        reasoning_modes: entry.reasoning_modes.clone(),
        workflow: None,
        privacy_note: entry.privacy_note.clone(),
        media: None,
    }
}

fn comfy_row(
    model: &crate::models::ComfyUiModel,
    location: ModelLocation,
    roles: &[(&'static str, String)],
) -> ModelRow {
    ModelRow {
        source: "ComfyUI".into(),
        target: "comfyui".into(),
        model: model.file.clone(),
        types: vec![model.modality.map_or(UNKNOWN.into(), word::<MediaModality>)],
        types_assumed: false,
        tool_use: Some(false),
        location,
        cost: if location == ModelLocation::Local {
            ModelCostHint::Free
        } else {
            ModelCostHint::Unknown
        },
        state: if model.family.is_some() {
            ModelState::Untried
        } else {
            ModelState::Blocked
        },
        reason: model
            .family
            .is_none()
            .then(|| "workflow_not_chosen".to_string()),
        blocked_until: None,
        last_answered_at: None,
        roles: roles
            .iter()
            .filter(|(_, chosen)| *chosen == model.file)
            .map(|(role, _)| (*role).to_string())
            .collect(),
        reasoning_modes: Vec::new(),
        workflow: model.family.map(word),
        privacy_note: None,
        media: None,
    }
}

/// A ComfyUI workflow the user saved and approved, listed even when its server is off:
/// it may run on another one than the usual.
fn saved_row(saved: &crate::api::media_workflows::GraphSummary) -> ModelRow {
    let mut types: Vec<String> = Vec::new();
    for output in &saved.outputs {
        let kind = output.kind.as_str().to_string();
        if !types.contains(&kind) {
            types.push(kind);
        }
    }
    let local = on_this_machine(&saved.address);
    ModelRow {
        source: format!("ComfyUI · {}", saved.name),
        target: "comfyui".into(),
        model: saved.model.clone(),
        types,
        types_assumed: false,
        tool_use: Some(false),
        location: if local {
            ModelLocation::Local
        } else {
            ModelLocation::Remote
        },
        cost: if local {
            ModelCostHint::Free
        } else {
            ModelCostHint::Unknown
        },
        state: if saved.last_success.is_some() {
            ModelState::Answered
        } else {
            ModelState::Untried
        },
        reason: None,
        blocked_until: None,
        last_answered_at: saved
            .last_success
            .as_ref()
            .and_then(|made| chrono::DateTime::parse_from_rfc3339(&made.at).ok())
            .map(|at| at.with_timezone(&Utc)),
        roles: Vec::new(),
        reasoning_modes: Vec::new(),
        workflow: Some(saved.description.clone()).filter(|text| !text.is_empty()),
        privacy_note: None,
        media: None,
    }
}

/// The filters, as a tool declares them.
pub fn query_schema() -> serde_json::Value {
    serde_json::json!({
        "type": {"type": "string", "enum": MODEL_TYPES},
        "free": {"type": "boolean"},
        "local": {"type": "boolean"},
        "usable": {"type": "boolean", "description": "Media: can start; else answered."},
        "query": {"type": "string"},
        "limit": {"type": "integer"},
        "offset": {"type": "integer"},
        "refresh": {"type": "boolean"},
    })
}

fn unknown_type(query: &ModelQuery) -> Option<String> {
    let kind = query.kind.as_deref()?;
    (!MODEL_TYPES.contains(&kind)).then(|| {
        format!(
            "unknown type `{kind}`: use one of {}",
            MODEL_TYPES.join(", ")
        )
    })
}

fn by_source(rows: &[ModelRow]) -> BTreeMap<String, SourceSummary> {
    let mut sources: BTreeMap<String, SourceSummary> = BTreeMap::new();
    for row in rows {
        let line = sources.entry(row.target.clone()).or_default();
        line.source.clone_from(&row.source);
        line.models += 1;
        line.answered += usize::from(row.state == ModelState::Answered);
        line.blocked += usize::from(row.state == ModelState::Blocked);
    }
    sources
}

/// Apply the filters, put the rows an agent can use first, and keep a page.
/// `Err` names the unknown type.
fn select(mut rows: Vec<ModelRow>, query: &ModelQuery) -> Result<ModelInventory, String> {
    if let Some(refusal) = unknown_type(query) {
        return Err(refusal);
    }
    let words: Vec<String> = query
        .query
        .as_deref()
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    rows.retain(|row| {
        let text = format!("{} {} {}", row.source, row.target, row.model).to_lowercase();
        words.iter().all(|word| text.contains(word))
    });
    let mut left_out_unknown = BTreeMap::new();
    let mut keep = |name: &'static str, known: Option<bool>| {
        if known.is_none() {
            *left_out_unknown.entry(name).or_insert(0) += 1;
        }
        known == Some(true)
    };
    if let Some(kind) = query.kind.as_deref() {
        rows.retain(|row| {
            let listed = row.types.iter().any(|known| known == kind);
            let silent = row.types == [UNKNOWN] || (kind == "agentic" && row.tool_use.is_none());
            keep("type", (listed || !silent).then_some(listed))
        });
    }
    if let Some(free) = query.free {
        rows.retain(|row| {
            let known = row.cost != ModelCostHint::Unknown;
            keep(
                "free",
                known.then_some((row.cost == ModelCostHint::Free) == free),
            )
        });
    }
    if let Some(local) = query.local {
        rows.retain(|row| {
            let known = row.location != ModelLocation::Unknown;
            keep(
                "local",
                known.then_some((row.location == ModelLocation::Local) == local),
            )
        });
    }
    if let Some(usable) = query.usable {
        rows.retain(|row| {
            keep(
                "usable",
                match row.state {
                    ModelState::Answered => Some(usable),
                    ModelState::Blocked => Some(!usable),
                    ModelState::Untried => None,
                },
            )
        });
    }
    rows.sort_by(|a, b| {
        (a.state, a.roles.is_empty())
            .cmp(&(b.state, b.roles.is_empty()))
            .then(b.last_answered_at.cmp(&a.last_answered_at))
            .then_with(|| (&a.source, &a.model).cmp(&(&b.source, &b.model)))
    });
    let total = rows.len();
    let asked = ModelQuery {
        refresh: None,
        ..query.clone()
    };
    let sources = if asked == ModelQuery::default() {
        by_source(&rows)
    } else {
        BTreeMap::new()
    };
    rows.drain(..query.offset.unwrap_or(0).min(total));
    rows.truncate(query.limit.unwrap_or(DEFAULT_LIMIT).clamp(1, MAX_LIMIT));
    Ok(ModelInventory {
        total,
        shown: rows.len(),
        models: rows,
        sources,
        left_out_unknown,
        old_model_lists: Vec::new(),
        old_model_lists_note: None,
        connection_problems: BTreeMap::new(),
        unread_sources: BTreeMap::new(),
        refresh_incomplete: false,
    })
}

/// A past answer remains useful history. Only a fresh transport failure
/// overrides it, without erasing a more specific refusal or its expiry.
fn apply_connectivity(
    rows: &mut [ModelRow],
    observations: &[(
        String,
        crate::core::endpoint_reachability::EndpointObservation,
    )],
    now: DateTime<Utc>,
) -> BTreeMap<String, WorkerConnectivity> {
    let problems: BTreeMap<_, _> = observations
        .iter()
        .filter_map(|(id, observation)| {
            let status = crate::api::orchestration::connection_connectivity(Some(observation), now);
            status
                .unreachable_reason
                .is_some()
                .then(|| (store::http_runtime_target_id(id), status))
        })
        .collect();
    for model in rows {
        let unreachable = problems
            .get(&model.target)
            .is_some_and(|status| status.state == WorkerConnectivityState::Unreachable);
        if unreachable && model.state != ModelState::Blocked {
            model.state = ModelState::Blocked;
            model.reason = Some("connection_unreachable".into());
        }
    }
    problems
}

pub(super) fn cli_agents() -> [AgentType; 7] {
    [
        AgentType::ClaudeCode,
        AgentType::Codex,
        AgentType::OpenCode,
        AgentType::GeminiCli,
        AgentType::Kiro,
        AgentType::CopilotCli,
        AgentType::Vibe,
    ]
}

/// Whether the Ollama Kronn uses runs `model` here, so for free. Its `cloud`
/// models run on the servers of Ollama.
pub(super) fn ollama_runs_here(state: &AppState, model: &str) -> bool {
    let url =
        crate::api::ollama_health::resolve_base_url_pub(state.ollama_base_url_override.as_deref());
    on_this_machine(&url) && !model.ends_with("cloud")
}

fn on_this_machine(endpoint: &str) -> bool {
    crate::agents::ollama_memory::server_is_local(endpoint)
        || (crate::core::env::is_docker()
            && crate::agents::ollama_memory::names_docker_host(endpoint))
}

fn start_blocker(start: AgentStart) -> Option<&'static str> {
    match start {
        AgentStart::Ready => None,
        AgentStart::NotInstalled => Some("agent_not_installed"),
        AgentStart::TurnedOff => Some("agent_turned_off"),
        AgentStart::NativeNotEnabled => Some("native_not_enabled"),
    }
}

fn tier_roles(
    agent: &AgentType,
    tiers: &crate::models::ModelTiersConfig,
) -> Vec<(&'static str, String)> {
    [
        ("economy", ModelTier::Economy),
        ("default", ModelTier::Default),
        ("reasoning", ModelTier::Reasoning),
    ]
    .into_iter()
    .filter_map(|(role, tier)| {
        crate::agents::runner::resolve_model_flag(agent, tier, Some(tiers))
            .map(|model| (role, model))
    })
    .collect()
}

fn connection_roles(connection: &ExternalApiConnection) -> Vec<(&'static str, String)> {
    [
        ("economy", &connection.economy_model),
        ("default", &connection.default_model),
        ("reasoning", &connection.reasoning_model),
        ("decision", &connection.decision_model),
        ("image", &connection.image_model),
        ("video", &connection.video_model),
    ]
    .into_iter()
    .filter_map(|(role, model)| model.clone().map(|model| (role, model)))
    .collect()
}

/// Read the lists older than [`LIVE_CATALOG_TTL`] again, at once: the CLI agents
/// that can start, Ollama and the connections. No model is called. A source that
/// does not answer keeps its known list. `false`: `budget` ended first.
async fn refresh_lists(state: &AppState, budget: std::time::Duration) -> anyhow::Result<bool> {
    let config = state.config.read().await.clone();
    let usable = crate::workflows::run_preflight::usable_agents(state).await;
    let connections = state
        .db
        .with_read_conn(external_api_connections::list)
        .await?;
    let agents = cli_agents().into_iter().filter(|agent| {
        let start = crate::workflows::run_preflight::agent_start(agent, &usable, &config);
        start_blocker(start).is_none()
    });
    let clis = futures::future::join_all(agents.map(|agent| async move {
        if let Err(error) = refresh_if_stale(&state.db, agent.clone(), false).await {
            tracing::warn!(?agent, %error, "model list not read again");
        }
    }));
    let https = futures::future::join_all(connections.iter().map(|connection| async move {
        let target = store::http_runtime_target_id(&connection.id);
        crate::core::uplink_state::refresh_stale_http_catalog(state, &target).await;
    }));
    let local = async {
        if !config.disabled_agents.contains(&AgentType::Ollama) {
            refresh_ollama_list(state).await;
        }
    };
    let all = async { tokio::join!(clis, https, local) };
    Ok(tokio::time::timeout(budget, all).await.is_ok())
}

async fn refresh_ollama_list(state: &AppState) {
    let ollama = store::agent_runtime_target_id(&AgentType::Ollama);
    let log = state
        .db
        .with_read_conn(move |conn| store::get_refresh_log(conn, &ollama))
        .await;
    let recent = log.ok().flatten().is_some_and(|log| {
        (Utc::now() - log.last_attempt_at)
            .to_std()
            .unwrap_or_default()
            <= LIVE_CATALOG_TTL
    });
    if recent {
        return;
    }
    let base =
        crate::api::ollama_health::resolve_base_url_pub(state.ollama_base_url_override.as_deref());
    if let Err(error) = refresh_ollama_catalog_at(&state.db, &base).await {
        tracing::warn!(%error, "Ollama model list not read again");
    }
}

/// Read the list of a model server again when it is old, so a model it does not
/// have is refused before anything starts.
pub(super) async fn refresh_target(state: &AppState, agent: &AgentType, connection: Option<&str>) {
    if let Some(connection) = connection {
        let target = store::http_runtime_target_id(connection);
        crate::core::uplink_state::refresh_stale_http_catalog(state, &target).await;
    } else if *agent == AgentType::Ollama {
        refresh_ollama_list(state).await;
    }
}

/// Read every source and answer the query. No model is called: only ComfyUI,
/// which keeps no list in Kronn, is asked for its files.
pub async fn read(
    state: &AppState,
    query: &ModelQuery,
) -> anyhow::Result<Result<ModelInventory, String>> {
    if let Some(refusal) = unknown_type(query) {
        return Ok(Err(refusal));
    }
    // A new installation has read no list yet: its first question reads them.
    let refresh = match query.refresh {
        Some(asked) => asked,
        None => state
            .db
            .with_read_conn(store::list_refresh_logs)
            .await?
            .is_empty(),
    };
    let refresh_incomplete = refresh && !refresh_lists(state, REFRESH_BUDGET).await?;
    let config = state.config.read().await.clone();
    let usable = crate::workflows::run_preflight::usable_agents(state).await;
    let refused_sign_in: Vec<AgentType> = crate::agents::detect_configured(&state.config)
        .await
        .into_iter()
        .filter(|detection| detection.auth_ready == Some(false))
        .map(|detection| detection.agent_type)
        .collect();
    let (entries, connections, answered, logs, cooldowns, made) = state
        .db
        .with_read_conn(|conn| {
            Ok((
                store::list_all(conn)?,
                external_api_connections::list(conn)?,
                store::last_discussion_answers(conn)?,
                store::list_refresh_logs(conn)?,
                crate::core::agent_fallback::list_cooldowns(conn, Utc::now())?,
                crate::db::media_jobs::history(conn)?,
            ))
        })
        .await?;
    let mut sources: HashMap<String, Source<'_>> = HashMap::new();
    let start = |agent: &AgentType| {
        start_blocker(crate::workflows::run_preflight::agent_start(
            agent, &usable, &config,
        ))
        .or_else(|| {
            refused_sign_in
                .contains(agent)
                .then_some("sign_in_required")
        })
    };
    for agent in cli_agents() {
        sources.insert(
            store::agent_runtime_target_id(&agent),
            Source {
                label: format!("{agent:?}"),
                // OpenCode can be set to a model of this machine.
                location: if agent == AgentType::OpenCode {
                    ModelLocation::Unknown
                } else {
                    ModelLocation::Remote
                },
                runs_tools: true,
                declares_types: true,
                blocked: start(&agent),
                pauses: pauses(&cooldowns, Some(&agent), None),
                roles: tier_roles(&agent, &config.agents.model_tiers),
                answered: &answered,
                answers_as: Some(format!("{agent:?}")),
            },
        );
    }
    let ollama =
        crate::api::ollama_health::resolve_base_url_pub(state.ollama_base_url_override.as_deref());
    sources.insert(
        store::agent_runtime_target_id(&AgentType::Ollama),
        Source {
            label: "Ollama".into(),
            location: if on_this_machine(&ollama) {
                ModelLocation::Local
            } else {
                ModelLocation::Remote
            },
            runs_tools: false,
            declares_types: true,
            blocked: start(&AgentType::Ollama),
            pauses: pauses(&cooldowns, Some(&AgentType::Ollama), None),
            roles: tier_roles(&AgentType::Ollama, &config.agents.model_tiers),
            answered: &answered,
            answers_as: Some("Ollama".into()),
        },
    );
    for connection in &connections {
        let family = [AgentType::LiteLlm, AgentType::Nvidia]
            .into_iter()
            .find(|agent| external_api_connections::is_legacy_row_of(connection, agent));
        let mut roles = connection_roles(connection);
        if let Some(family) = &family {
            roles.extend(tier_roles(family, &config.agents.model_tiers));
        }
        let endpoint = connection.endpoint.as_deref().unwrap_or_default().trim();
        sources.insert(
            store::http_runtime_target_id(&connection.id),
            Source {
                label: connection.display_name.clone(),
                // A server on this machine may forward to a paid provider.
                location: if endpoint.is_empty() || on_this_machine(endpoint) {
                    ModelLocation::Unknown
                } else {
                    ModelLocation::Remote
                },
                runs_tools: false,
                declares_types: connection.origin_preset
                    == crate::models::ExternalApiConnectionPreset::OpenRouter,
                blocked: if endpoint.is_empty() {
                    Some("connection_incomplete")
                } else if family
                    .as_ref()
                    .is_some_and(|family| config.disabled_agents.contains(family))
                {
                    Some("agent_turned_off")
                } else {
                    None
                },
                pauses: pauses(&cooldowns, family.as_ref(), Some(&connection.id)),
                roles,
                answered: &answered,
                answers_as: family.map(|family| format!("{family:?}")),
            },
        );
    }
    let mut rows: Vec<ModelRow> = entries
        .iter()
        .filter_map(|entry| Some(row(sources.get(&entry.runtime_target_id)?, entry)))
        .collect();

    let mut unread_sources = BTreeMap::new();
    let base = crate::api::comfyui::base_url(&config.comfyui);
    let (observations, version) = tokio::join!(
        crate::api::orchestration::bounded_connection_reachability(&connections),
        crate::api::comfyui::probe_version(&base),
    );
    let observations =
        crate::api::orchestration::connection_verdicts(state, &connections, observations, None)
            .await;
    if version.is_none() {
        if crate::api::comfyui::install_dir(&config.comfyui).is_dir()
            || crate::api::comfyui::local_connection(&config.comfyui).is_some()
        {
            unread_sources.insert("ComfyUI".to_string(), "not_running".to_string());
        }
    } else {
        let location = if on_this_machine(&base) {
            ModelLocation::Local
        } else {
            ModelLocation::Remote
        };
        let roles = crate::api::comfyui::local_connection(&config.comfyui)
            .as_ref()
            .map(connection_roles)
            .unwrap_or_default();
        match crate::api::comfyui::installed_models(&base, &config.comfyui).await {
            Ok(models) => rows.extend(models.iter().map(|m| comfy_row(m, location, &roles))),
            Err(_) => {
                unread_sources.insert("ComfyUI".to_string(), "list_unreadable".to_string());
            }
        }
    }

    let saved = crate::api::media_workflows::ready(state).await?;
    rows.extend(saved.iter().map(saved_row));

    let fresh = |target: &str| {
        logs.iter().any(|log| {
            log.runtime_target_id == target
                && log.last_error_reason.is_none()
                && log
                    .last_live_success_at
                    .is_some_and(|at| Utc::now() - at <= OLD_LIST)
        })
    };
    let mut old_model_lists: Vec<String> = sources
        .iter()
        .filter(|(target, _)| {
            !fresh(target) && entries.iter().any(|e| &e.runtime_target_id == *target)
        })
        .map(|(_, source)| source.label.clone())
        .collect();
    old_model_lists.sort();
    media_facts::apply_history(&mut rows, &made);
    let connection_problems = apply_connectivity(&mut rows, &observations, Utc::now());
    let mut left = query.clone();
    if media_facts::keep_usable(&config, &mut rows, query, &connections) {
        left.usable = None;
    }
    let mut inventory = match select(rows, &left) {
        Ok(inventory) => inventory,
        Err(refusal) => return Ok(Err(refusal)),
    };
    media_facts::describe(
        state,
        &config,
        &mut inventory.models,
        query.kind.as_deref(),
        &connections,
        &made,
    )
    .await;
    Ok(Ok(ModelInventory {
        old_model_lists_note: (!old_model_lists.is_empty()).then_some(
            "The list of models of these sources is over a day old or could not be refreshed. It says nothing about the connection: `agent_list` does.",
        ),
        old_model_lists,
        connection_problems,
        unread_sources,
        refresh_incomplete,
        ..inventory
    }))
}

/// GET /api/models — every model of this Kronn, filtered.
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<ModelQuery>,
) -> Json<ApiResponse<ModelInventory>> {
    Json(match read(&state, &query).await {
        Ok(Ok(inventory)) => ApiResponse::ok(inventory),
        Ok(Err(refusal)) => ApiResponse::err_coded(ApiErrorCode::Validation, refusal),
        Err(error) => ApiResponse::err_coded(
            ApiErrorCode::Internal,
            format!("Failed to read the models: {error}"),
        ),
    })
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "model_inventory_tests.rs"]
mod tests;
