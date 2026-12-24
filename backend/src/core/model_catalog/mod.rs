//! KT-531 model catalog resolution contract.
//!
//! Resolution order is fixed and never reordered by a caller: live discovery,
//! then the last valid live snapshot (flagged `Cached`, explicitly stale), then
//! an operator manual entry, then a one-time migrated seed. This module owns discovery
//! orchestration (timeout + normalized error classification), the TTL that
//! decides when a consumer should re-run discovery instead of reusing the
//! last snapshot, and the preflight helper shared by every launch surface
//! (discussion, Quick Prompt, comparison, workflow step).
//!
//! HTTP model providers use the same persistence and reconciliation contract
//! as CLI families. Their transport and codec remain owned by
//! `external_api_connections`; only the stable catalog target identity is
//! shared here.

pub mod acp_discovery;
pub mod claude_discovery;
pub mod codex_discovery;
pub mod ollama_discovery;

use std::time::Duration;
use std::{collections::HashMap, sync::LazyLock};

use chrono::Utc;
use tokio::time::timeout;

use crate::db::model_catalog::{self as db, DiscoveredModel};
use crate::db::Database;
use crate::models::{
    AgentType, AppConfig, CatalogListing, CatalogModelEntry, CatalogPreflightFailure,
    CatalogPreflightResolution, CatalogPreflightWarning, CatalogReasonCode,
    CatalogReplacementSource, CatalogTierVerdict, ModelAvailability, ModelCatalogAlert,
    ModelCatalogReference, ModelCatalogReferenceKind, ModelCatalogView, ModelProvenance, ModelTier,
    ModelTierConfig, ModelTiersConfig, ModelUnavailableReason, StepType,
};

/// How long a successful live snapshot is trusted before a consumer should
/// treat it as stale. Refresh is always triggered explicitly (a selector
/// opening, a preflight check, an operator recheck) — this constant only
/// decides whether that trigger re-runs discovery or reuses the DB snapshot.
pub const LIVE_CATALOG_TTL: Duration = Duration::from_secs(600);

/// Bound on one discovery attempt: process spawn, handshake and listing.
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(20);

static RESOLVED_TIERS: LazyLock<std::sync::RwLock<HashMap<(String, u8), String>>> =
    LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));

/// The runner starts after catalogue preflight, on a synchronous hot path. Keep
/// the discovered effort modes alongside the tier projection so it can reject a
/// stale or incompatible preset without inventing a provider-wide effort list.
type ReasoningModesByModel = HashMap<(String, String), Vec<String>>;
static RESOLVED_REASONING_MODES: LazyLock<std::sync::RwLock<ReasoningModesByModel>> =
    LazyLock::new(|| std::sync::RwLock::new(HashMap::new()));

/// What the catalogue says about tool calls per model, projected like the tier
/// map so the runner can gate its tool executor synchronously (KT-1600):
/// `true` = listed with `tools`, `false` = listed as a chat model without it.
/// A model in neither state is *unknown* — never refreshed since the catalogue
/// learned this word — and is not a "no".
type ToolSupport = HashMap<(String, String), bool>;
static RESOLVED_TOOL_SUPPORT: LazyLock<std::sync::RwLock<ToolSupport>> =
    LazyLock::new(|| std::sync::RwLock::new(ToolSupport::new()));

/// Capability word marking a model that accepts tool declarations.
pub const CAPABILITY_TOOLS: &str = "tools";
/// Capability word recorded when discovery read a chat model's capabilities
/// and `tools` was not among them. Without it a row saved before `tools` was
/// recorded would look the same as a model that cannot take tool calls.
pub const CAPABILITY_NO_TOOLS: &str = "no-tools";

/// What the live catalogue knows of this exact model's tool support: `Some`
/// when discovery decided, `None` while it has not (the caller keeps the
/// executor attached rather than strip tools from a run that had them).
pub fn model_tool_support(agent_type: &AgentType, model_id: &str) -> Option<bool> {
    let target = db::agent_runtime_target_id(agent_type);
    RESOLVED_TOOL_SUPPORT
        .read()
        .ok()
        .and_then(|models| models.get(&(target, model_id.to_owned())).copied())
}

/// Test seam: replace the projected tool support, `(agent, model, supported)`.
#[cfg(any(all(test, feature = "full-tests"), feature = "test-support"))]
pub fn set_tool_support_for_test(models: &[(AgentType, &str, bool)]) {
    let projected = models
        .iter()
        .map(|(agent, model, supported)| {
            (
                (db::agent_runtime_target_id(agent), (*model).to_owned()),
                *supported,
            )
        })
        .collect();
    if let Ok(mut catalog) = RESOLVED_TOOL_SUPPORT.write() {
        *catalog = projected;
    }
}

fn tier_key(tier: ModelTier) -> u8 {
    match tier {
        ModelTier::Economy => 0,
        ModelTier::Default => 1,
        ModelTier::Reasoning => 2,
    }
}

/// Synchronous hot-path lookup used by the runner after startup/API writes
/// have projected the durable catalog into memory.
pub fn assigned_model_for_agent(agent_type: &AgentType, tier: ModelTier) -> Option<String> {
    let target = db::agent_runtime_target_id(agent_type);
    RESOLVED_TIERS
        .read()
        .ok()
        .and_then(|catalog| catalog.get(&(target, tier_key(tier))).cloned())
}

/// Returns the modes the durable catalogue discovered for this exact runtime
/// target and model. `None` means the model is not in the current projection;
/// callers must not send an effort option in that case.
pub fn reasoning_modes_for_agent_model(
    agent_type: &AgentType,
    model_id: &str,
) -> Option<Vec<String>> {
    let target = db::agent_runtime_target_id(agent_type);
    RESOLVED_REASONING_MODES
        .read()
        .ok()
        .and_then(|catalog| catalog.get(&(target, model_id.to_owned())).cloned())
}

/// Historical per-agent tier defaults used by the one-time seed migration and
/// as the last same-agent fallback when a configured model disappears. A
/// fallback is still accepted only when this exact identity is live in the
/// durable catalogue; these literals never bypass discovery.
pub fn agent_default_for_tier(agent_type: &AgentType, tier: ModelTier) -> Option<String> {
    match (agent_type, tier) {
        (AgentType::ClaudeCode, ModelTier::Economy) => Some("haiku".into()),
        (AgentType::ClaudeCode, ModelTier::Default) => Some("sonnet".into()),
        (AgentType::ClaudeCode, ModelTier::Reasoning) => Some("opus".into()),
        (AgentType::Codex, ModelTier::Economy) => Some("gpt-5.6-luna".into()),
        (AgentType::Codex, ModelTier::Reasoning) => Some("gpt-5.6-sol".into()),
        (AgentType::GeminiCli, ModelTier::Economy) => Some("gemini-2.5-flash".into()),
        (AgentType::GeminiCli, ModelTier::Reasoning) => Some("gemini-3.1-pro-preview".into()),
        (AgentType::Ollama, ModelTier::Economy | ModelTier::Default) => Some("qwen3:8b".into()),
        (AgentType::Ollama, ModelTier::Reasoning) => Some("qwen3:30b-a3b".into()),
        _ => None,
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn migrated_default(agent_type: &AgentType, tier: ModelTier) -> Option<String> {
    agent_default_for_tier(agent_type, tier)
}

pub async fn refresh_runtime_cache(database: &Database) -> anyhow::Result<()> {
    let entries = database.with_read_conn(db::list_all).await?;
    let mut resolved = HashMap::new();
    let mut reasoning_modes = HashMap::new();
    let mut tool_support = ToolSupport::new();
    for entry in entries {
        if entry.availability == ModelAvailability::Available {
            let listed = |word: &str| entry.capabilities.iter().any(|c| c == word);
            if listed(CAPABILITY_TOOLS) {
                tool_support.insert(
                    (entry.runtime_target_id.clone(), entry.model_id.clone()),
                    true,
                );
            } else if listed(CAPABILITY_NO_TOOLS) {
                tool_support.insert(
                    (entry.runtime_target_id.clone(), entry.model_id.clone()),
                    false,
                );
            }
            reasoning_modes.insert(
                (entry.runtime_target_id.clone(), entry.model_id.clone()),
                entry.reasoning_modes.clone(),
            );
        }
        let Some(tier) = entry.tier_assignment else {
            continue;
        };
        if entry.availability != ModelAvailability::Available {
            continue;
        }
        resolved.insert((entry.runtime_target_id, tier_key(tier)), entry.model_id);
    }
    if let Ok(mut catalog) = RESOLVED_TIERS.write() {
        *catalog = resolved;
    }
    if let Ok(mut catalog) = RESOLVED_REASONING_MODES.write() {
        *catalog = reasoning_modes;
    }
    if let Ok(mut catalog) = RESOLVED_TOOL_SUPPORT.write() {
        *catalog = tool_support;
    }
    Ok(())
}

/// Convert the former embedded CLI catalogue and current operator overrides
/// exactly once. These values are migration input only; live/manual catalog
/// rows become the runtime source after bootstrap.
pub async fn migrate_hardcoded_catalog_once(
    database: &Database,
    config: &AppConfig,
) -> anyhow::Result<()> {
    let already_done = database.with_read_conn(db::migration_already_ran).await?;
    if !already_done {
        let tiers = config.agents.model_tiers.clone();
        database
            .with_conn(move |conn| {
                if db::migration_already_ran(conn)? {
                    return Ok(());
                }
                let chat = vec!["chat".to_string()];
                let seed = |conn: &rusqlite::Connection,
                            agent: AgentType,
                            model: &str,
                            tier: ModelTier,
                            reasoning: &[&str]|
                 -> anyhow::Result<()> {
                    // Historical defaults are fallback data, not competing
                    // assignments for a tier the operator already configured.
                    let tier_assignment = match crate::agents::runner::configured_model_flag(
                        &agent,
                        tier,
                        Some(&tiers),
                    ) {
                        Some(configured) if configured != model => None,
                        _ => Some(tier),
                    };
                    db::insert_migrated_seed(
                        conn,
                        &agent,
                        model,
                        model,
                        tier_assignment,
                        &chat,
                        &reasoning
                            .iter()
                            .map(|value| (*value).to_string())
                            .collect::<Vec<_>>(),
                    )
                };
                seed(
                    conn,
                    AgentType::ClaudeCode,
                    "haiku",
                    ModelTier::Economy,
                    &[],
                )?;
                seed(
                    conn,
                    AgentType::ClaudeCode,
                    "sonnet",
                    ModelTier::Default,
                    &[],
                )?;
                seed(
                    conn,
                    AgentType::ClaudeCode,
                    "opus",
                    ModelTier::Reasoning,
                    &[],
                )?;
                seed(
                    conn,
                    AgentType::Codex,
                    "gpt-5.6-luna",
                    ModelTier::Economy,
                    &["low", "medium", "high"],
                )?;
                seed(
                    conn,
                    AgentType::Codex,
                    "gpt-5.6-sol",
                    ModelTier::Reasoning,
                    &["low", "medium", "high", "xhigh"],
                )?;
                seed(
                    conn,
                    AgentType::GeminiCli,
                    "gemini-2.5-flash",
                    ModelTier::Economy,
                    &[],
                )?;
                seed(conn, AgentType::Ollama, "qwen3:8b", ModelTier::Default, &[])?;
                seed(
                    conn,
                    AgentType::Ollama,
                    "qwen3:30b-a3b",
                    ModelTier::Reasoning,
                    &[],
                )?;
                seed(
                    conn,
                    AgentType::GeminiCli,
                    "gemini-3.1-pro-preview",
                    ModelTier::Reasoning,
                    &[],
                )?;

                for (agent, cfg) in [
                    (AgentType::ClaudeCode, &tiers.claude_code),
                    (AgentType::Codex, &tiers.codex),
                    (AgentType::OpenCode, &tiers.open_code),
                    (AgentType::GeminiCli, &tiers.gemini_cli),
                    (AgentType::Kiro, &tiers.kiro),
                    (AgentType::CopilotCli, &tiers.copilot_cli),
                    (AgentType::Vibe, &tiers.vibe),
                    (AgentType::Ollama, &tiers.ollama),
                ] {
                    seed_configured_tiers(conn, agent, cfg)?;
                }
                db::mark_migration_done(conn)
            })
            .await?;
    }
    refresh_runtime_cache(database).await
}

fn seed_configured_tiers(
    conn: &rusqlite::Connection,
    agent: AgentType,
    config: &ModelTierConfig,
) -> anyhow::Result<()> {
    for (tier, model) in [
        (ModelTier::Economy, config.economy.as_deref()),
        (ModelTier::Default, config.default.as_deref()),
        (ModelTier::Reasoning, config.reasoning.as_deref()),
    ] {
        if let Some(model) = model.filter(|value| !value.trim().is_empty()) {
            db::insert_migrated_seed(
                conn,
                &agent,
                model,
                model,
                Some(tier),
                &["chat".to_string()],
                &[],
            )?;
        }
    }
    Ok(())
}

/// What a listing proves about the models it does not contain.
#[derive(Debug, Clone, PartialEq)]
pub enum ServedListing {
    /// Every page, hidden models included: an absent identity is not served.
    Complete(Vec<String>),
    /// Cut short (page cap, repeated cursor): an absence proves nothing.
    Partial,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DiscoveryOutcome {
    Live(Vec<DiscoveredModel>),
    /// A listing whose completeness is known: `models` feed the pickers, while
    /// `served` alone decides whether an absent identity is refuted.
    Listing {
        models: Vec<DiscoveredModel>,
        served: ServedListing,
    },
    AuthRequired(String),
    Timeout,
    CliMissing(String),
    InvalidCatalog(String),
    ProviderError(String),
    /// No live discovery path exists for this runtime (e.g. an ACP implementation that
    /// negotiates successfully but exposes no model catalogue) — resolution
    /// falls through to cache/manual/migrated.
    Unsupported,
}

/// The seven CLI-based runtimes KT-531 governs.
pub fn is_catalog_managed(agent_type: &AgentType) -> bool {
    matches!(
        agent_type,
        AgentType::ClaudeCode
            | AgentType::Codex
            | AgentType::OpenCode
            | AgentType::GeminiCli
            | AgentType::Kiro
            | AgentType::CopilotCli
            | AgentType::Vibe
    )
}

async fn discover(agent_type: &AgentType) -> DiscoveryOutcome {
    #[cfg(any(test, feature = "test-support"))]
    if let Ok(outcome) = TEST_DISCOVERY.try_with(Clone::clone) {
        let _ = TEST_DISCOVERY_CALLS.try_with(|calls| calls.set(calls.get() + 1));
        return outcome;
    }
    bounded_discovery(agent_type, discover_inner(agent_type)).await
}

async fn bounded_discovery(
    agent_type: &AgentType,
    discovery: impl std::future::Future<Output = DiscoveryOutcome>,
) -> DiscoveryOutcome {
    // OpenCode opens a real ACP session, including its configured MCP servers.
    // The usual discovery deadline can expire before a single server times out.
    let budget = match agent_type {
        AgentType::OpenCode => crate::acp::SESSION_SETUP_TIMEOUT,
        _ => DISCOVERY_TIMEOUT,
    };
    match timeout(budget, discovery).await {
        Ok(outcome) => outcome,
        Err(_) => DiscoveryOutcome::Timeout,
    }
}

#[cfg(any(test, feature = "test-support"))]
tokio::task_local! {
    static TEST_DISCOVERY: DiscoveryOutcome;
    static TEST_DISCOVERY_CALLS: std::cell::Cell<usize>;
}

/// Test-only: a launch routed to a fixture transport has no CLI to discover, so
/// it resolves as a runtime without live discovery; an outer test scope wins.
#[cfg(any(test, feature = "test-support"))]
pub async fn test_routed_discovery<F: std::future::Future>(routed: bool, future: F) -> F::Output {
    if !routed || TEST_DISCOVERY.try_with(|_| ()).is_ok() {
        return future.await;
    }
    TEST_DISCOVERY
        .scope(DiscoveryOutcome::Unsupported, future)
        .await
}

async fn discover_inner(agent_type: &AgentType) -> DiscoveryOutcome {
    match agent_type {
        AgentType::OpenCode
        | AgentType::GeminiCli
        | AgentType::CopilotCli
        | AgentType::Kiro
        | AgentType::Vibe => acp_discovery::discover(agent_type).await,
        AgentType::Codex => codex_discovery::discover().await,
        AgentType::ClaudeCode => claude_discovery::discover().await,
        _ => DiscoveryOutcome::Unsupported,
    }
}

fn reason_for(outcome: &DiscoveryOutcome) -> Option<(ModelUnavailableReason, String)> {
    match outcome {
        DiscoveryOutcome::Live(_) | DiscoveryOutcome::Listing { .. } => None,
        DiscoveryOutcome::AuthRequired(detail) => {
            Some((ModelUnavailableReason::AuthRequired, detail.clone()))
        }
        DiscoveryOutcome::Timeout => Some((
            ModelUnavailableReason::Timeout,
            DISCOVERY_TIMEOUT_DETAIL.into(),
        )),
        DiscoveryOutcome::CliMissing(detail) => {
            Some((ModelUnavailableReason::CliMissing, detail.clone()))
        }
        DiscoveryOutcome::InvalidCatalog(detail) => {
            Some((ModelUnavailableReason::InvalidCatalog, detail.clone()))
        }
        DiscoveryOutcome::ProviderError(detail) => {
            Some((ModelUnavailableReason::ProviderError, detail.clone()))
        }
        DiscoveryOutcome::Unsupported => Some((
            ModelUnavailableReason::Unsupported,
            DISCOVERY_UNSUPPORTED_DETAIL.into(),
        )),
    }
}

/// The English sentence of a discovery that did not finish in time.
pub const DISCOVERY_TIMEOUT_DETAIL: &str = "discovery did not complete within the bound";
/// The English sentence of a runtime without live discovery.
pub const DISCOVERY_UNSUPPORTED_DETAIL: &str =
    "no live discovery path is implemented for this runtime";

/// KT-2003 — the code of a refresh error Kronn itself wrote, read back from
/// the refresh log (which stores the English sentence only). `None` for a
/// third-party text (a CLI's stderr, a provider's answer): the interface
/// quotes it as received.
pub fn refresh_error_code(agent_type: &AgentType, detail: &str) -> Option<CatalogReasonCode> {
    let full_access = crate::agents::runner::native_full_access_refusal_in(agent_type, "en");
    if detail == full_access
        || detail == crate::agents::runner::native_full_access_refusal(agent_type)
    {
        return Some(CatalogReasonCode::NativeFullAccessRequired {
            agent: crate::agents::runner::agent_settings_label(agent_type).to_string(),
        });
    }
    match detail {
        DISCOVERY_TIMEOUT_DETAIL => Some(CatalogReasonCode::DiscoveryTimeout),
        DISCOVERY_UNSUPPORTED_DETAIL => Some(CatalogReasonCode::DiscoveryUnsupported),
        _ => discovery_error_code(
            crate::agents::runner::agent_settings_label(agent_type).to_string(),
            detail,
        ),
    }
}

/// KT-2003 — the code of a fixed sentence a discovery module writes (CLI
/// missing, sign-in needed, unreadable catalogue, failed discovery), by kind.
/// A sentence that embeds a value Kronn did not write (an OS error, a CLI's
/// stderr, an ACP transport detail) is not among them and keeps its quote.
fn discovery_error_code(agent: String, detail: &str) -> Option<CatalogReasonCode> {
    use claude_discovery as claude;
    use codex_discovery as codex;
    use ollama_discovery as ollama;
    Some(match detail {
        claude::CLI_NOT_INSTALLED | claude::CLI_UNAVAILABLE => {
            CatalogReasonCode::AgentCliMissing { agent }
        }
        claude::AUTH_REQUIRED => CatalogReasonCode::AgentAuthRequired { agent },
        claude::INVALID_CATALOG | ollama::SCHEMA_INVALID | ollama::INVALID_MODEL_ID => {
            CatalogReasonCode::CatalogInvalid { agent }
        }
        ollama::RESPONSE_TOO_LARGE => CatalogReasonCode::CatalogTooLarge { agent },
        claude::DISCOVERY_FAILED => CatalogReasonCode::CliDiscoveryFailed { agent },
        ollama::HTTP_CLIENT_FAILED
        | ollama::REQUEST_FAILED
        | ollama::RESPONSE_UNREADABLE
        | codex::STDIN_UNAVAILABLE
        | codex::STDOUT_UNAVAILABLE
        | codex::STDOUT_CLOSED => CatalogReasonCode::DiscoveryFailed { agent },
        _ => {
            let status = ollama::http_error_status(detail)?;
            CatalogReasonCode::CatalogHttpError { agent, status }
        }
    })
}

/// KT-2003 — the code of an entry's `unavailable_detail` when Kronn wrote it
/// (the reconciliation's « disappeared », a proxy's not-found / access-denied
/// verdict), read back from the stored English sentence.
pub fn entry_reason_code(
    model_id: &str,
    reason: Option<ModelUnavailableReason>,
    detail: Option<&str>,
) -> Option<CatalogReasonCode> {
    let detail = detail?;
    match reason? {
        ModelUnavailableReason::Disappeared if detail == db::DISAPPEARED_DETAIL => {
            Some(CatalogReasonCode::ModelDisappeared {
                model_id: model_id.to_string(),
            })
        }
        reason @ (ModelUnavailableReason::NotFound | ModelUnavailableReason::AccessDenied) => {
            let status = detail
                .split_once("(HTTP ")
                .and_then(|(_, rest)| rest.split_once(')'))
                .and_then(|(status, _)| status.parse::<u16>().ok())?;
            (crate::api::lite_llm::model_failure_detail(reason, status) == detail).then_some(
                if reason == ModelUnavailableReason::AccessDenied {
                    CatalogReasonCode::ModelAccessDenied { status }
                } else {
                    CatalogReasonCode::ModelNotFound { status }
                },
            )
        }
        _ => None,
    }
}

/// Run discovery for one runtime and persist the result (reconciliation on
/// success, a refresh-log-only failure record otherwise), then return the
/// resulting view. Used by the manual "recheck" action and by the TTL-driven
/// refresh path.
pub async fn refresh_agent_catalog(
    db: &Database,
    agent_type: AgentType,
) -> anyhow::Result<ModelCatalogView> {
    refresh_if_stale(db, agent_type, true).await
}

/// Files OpenCode reads as a project's own configuration, relative to the
/// project directory. Their presence alone decides whether a project can offer
/// models the user-level configuration does not: the files are never opened, so
/// nothing they hold (a key, a header) can reach the catalogue.
const OPENCODE_PROJECT_CONFIGS: [&str; 4] = [
    "opencode.json",
    "opencode.jsonc",
    ".opencode/opencode.json",
    ".opencode/opencode.jsonc",
];

/// A project scope is one extra OpenCode process per refresh, so the number of
/// projects consulted is bounded; going past it is logged, never silent.
const MAX_OPENCODE_PROJECT_SCOPES: usize = 16;

/// OpenCode builds its model list per working directory, and a launch runs in
/// the project directory while discovery runs in a neutral one. A provider
/// declared only by a project's `opencode.json` — a local Ollama is the usual
/// case — is therefore offered to every run in that project yet invisible to
/// discovery. Keep, among `projects` (name, resolved directory), those that
/// carry their own OpenCode config; they are the only ones worth asking.
fn opencode_project_scopes(
    projects: &[(String, std::path::PathBuf)],
) -> (Vec<(String, std::path::PathBuf)>, bool) {
    let mut scopes: Vec<_> = projects
        .iter()
        .filter(|(_, dir)| {
            dir.is_dir()
                && OPENCODE_PROJECT_CONFIGS
                    .iter()
                    .any(|config| dir.join(config).is_file())
        })
        .cloned()
        .collect();
    if scopes.len() > MAX_OPENCODE_PROJECT_SCOPES {
        tracing::warn!(
            projects = scopes.len(),
            limit = MAX_OPENCODE_PROJECT_SCOPES,
            "more projects carry an OpenCode config than one refresh consults; the rest are left out"
        );
        scopes.truncate(MAX_OPENCODE_PROJECT_SCOPES);
        return (scopes, false);
    }
    (scopes, true)
}

/// Fold what OpenCode offers inside some projects into what it offers
/// everywhere. Every model comes from an OpenCode session response — nothing is
/// added by Kronn — and one already offered everywhere is not repeated. A model
/// only a project offers says so in its description, since it is absent from a
/// run in any other directory. A failed project scope is left out and logged
/// (its reason only): it never turns the refresh into a failure, because one
/// project's broken config must not take OpenCode away from every other project.
/// A failed global discovery is returned as it is, project results or not.
fn merge_project_scopes(
    global: DiscoveryOutcome,
    scoped: Vec<(String, DiscoveryOutcome)>,
    mut complete: bool,
) -> DiscoveryOutcome {
    let DiscoveryOutcome::Live(mut models) = global else {
        return global;
    };
    for (project, outcome) in scoped {
        match outcome {
            DiscoveryOutcome::Live(offered) => {
                for model in offered {
                    if models.iter().any(|known| known.model_id == model.model_id) {
                        continue;
                    }
                    let note = format!("Offered by OpenCode only inside the project {project}.");
                    models.push(DiscoveredModel {
                        description: Some(match model.description {
                            Some(description) => format!("{description} {note}"),
                            None => note,
                        }),
                        ..model
                    });
                }
            }
            other => {
                complete = false;
                let reason = reason_for(&other).map(|(reason, _)| reason);
                tracing::warn!(
                    project = %project,
                    ?reason,
                    "OpenCode discovery failed in a project directory; its own models are left out of this snapshot"
                );
            }
        }
    }
    if complete {
        DiscoveryOutcome::Live(models)
    } else {
        // A missing scope can be the only source of a local model. Keep the
        // positive observations without declaring absent models disappeared.
        DiscoveryOutcome::Listing {
            models,
            served: ServedListing::Partial,
        }
    }
}

/// OpenCode discovery: the neutral directory and every project scope, run
/// together so the whole refresh keeps one discovery bound.
async fn discover_opencode(db: &Database) -> DiscoveryOutcome {
    discover_opencode_with(db, |dir| async move {
        bounded_discovery(
            &AgentType::OpenCode,
            acp_discovery::discover_in(&AgentType::OpenCode, &dir),
        )
        .await
    })
    .await
}

/// `discover_opencode` with the per-directory discovery supplied, so the
/// project listing, the scope choice and the merge are testable without an
/// OpenCode process.
async fn discover_opencode_with<F, Fut>(db: &Database, discover_scope: F) -> DiscoveryOutcome
where
    F: Fn(std::path::PathBuf) -> Fut,
    Fut: std::future::Future<Output = DiscoveryOutcome>,
{
    // KT-2451 — a session in a project directory loads that project's plugins:
    // only where OpenCode runs at Accès complet, as a launch there would.
    let full = db
        .with_conn(|conn| {
            let origin = crate::db::trust::TrustOrigin::default();
            crate::core::access_launch::level_for(conn, &origin, &AgentType::OpenCode, false)
        })
        .await
        .is_ok_and(|level| level.0 == crate::models::TrustLevel::Full);
    let (scopes, complete) = db
        .with_conn(crate::db::projects::list_projects)
        .await
        .map(|projects| {
            let projects = projects
                .into_iter()
                .map(|project| {
                    let dir = crate::core::scanner::resolve_host_path(&project.path);
                    (project.name, dir)
                })
                .collect::<Vec<_>>();
            opencode_project_scopes(&projects)
        })
        .unwrap_or_else(|error| {
            tracing::warn!(%error, "could not list projects for OpenCode discovery; only the user-level catalogue is read");
            (Vec::new(), false)
        });
    let (scopes, complete) = if full || scopes.is_empty() {
        (scopes, complete)
    } else {
        tracing::info!("OpenCode is below Full access: its project scopes are not discovered");
        (Vec::new(), false)
    };
    let discover_scope = &discover_scope;
    let scoped = futures::future::join_all(
        scopes
            .into_iter()
            .map(|(name, dir)| async move { (name, discover_scope(dir).await) }),
    );
    let (global, scoped) = tokio::join!(discover(&AgentType::OpenCode), scoped);
    merge_project_scopes(global, scoped, complete)
}

async fn discover_and_reconcile(
    db: &Database,
    agent_type: AgentType,
) -> anyhow::Result<ModelCatalogView> {
    let runtime_target_id = db::agent_runtime_target_id(&agent_type);
    let outcome = match agent_type {
        AgentType::OpenCode => discover_opencode(db).await,
        _ => discover(&agent_type).await,
    };
    let at = agent_type.clone();
    let target = runtime_target_id.clone();
    match outcome {
        DiscoveryOutcome::Live(models) => {
            db.with_conn(move |conn| {
                let transaction = conn.unchecked_transaction()?;
                db::reconcile_live(&transaction, &target, &at, &models)?;
                transaction.commit()?;
                Ok(())
            })
            .await?;
        }
        DiscoveryOutcome::Listing { models, served } => {
            db.with_conn(move |conn| {
                let transaction = conn.unchecked_transaction()?;
                let refutation = match &served {
                    ServedListing::Complete(ids) => {
                        db::Refutation::Complete(ids.iter().map(String::as_str).collect())
                    }
                    ServedListing::Partial => db::Refutation::Nothing,
                };
                db::reconcile_listing(&transaction, &target, &at, &models, refutation)?;
                transaction.commit()?;
                Ok(())
            })
            .await?;
        }
        other => {
            if let Some((reason, detail)) = reason_for(&other) {
                db.with_conn(move |conn| {
                    db::record_refresh_failure(conn, &target, &at, reason, &detail)
                })
                .await?;
            }
        }
    }
    refresh_runtime_cache(db).await?;
    build_view(db, runtime_target_id, agent_type).await
}

/// Discover and reconcile the configured Ollama HTTP catalogue.
pub async fn refresh_ollama_catalog_at(
    database: &Database,
    base_url: &str,
) -> anyhow::Result<(
    ModelCatalogView,
    Result<Vec<ollama_discovery::OllamaTag>, DiscoveryOutcome>,
)> {
    let outcome = ollama_discovery::discover(base_url).await;
    let target = db::agent_runtime_target_id(&AgentType::Ollama);
    match &outcome {
        Ok(tags) => {
            crate::agents::runner::ollama_cache::refresh(base_url, tags).await;
            let known = ollama_capabilities(database, &target, base_url, tags).await;
            let models = ollama_discovery::discovered_models(tags, &known);
            let reconcile_target = target.clone();
            database
                .with_conn(move |conn| {
                    let transaction = conn.unchecked_transaction()?;
                    db::reconcile_live(
                        &transaction,
                        &reconcile_target,
                        &AgentType::Ollama,
                        &models,
                    )?;
                    transaction.commit()?;
                    Ok(())
                })
                .await?;
            refresh_runtime_cache(database).await?;
        }
        Err(error) => {
            if let Some((reason, detail)) = reason_for(error) {
                let failure_target = target.clone();
                database
                    .with_conn(move |conn| {
                        let transaction = conn.unchecked_transaction()?;
                        db::record_refresh_failure(
                            &transaction,
                            &failure_target,
                            &AgentType::Ollama,
                            reason,
                            &detail,
                        )?;
                        transaction.commit()?;
                        Ok(())
                    })
                    .await?;
            }
        }
    }
    let view = build_view(database, target, AgentType::Ollama).await?;
    Ok((view, outcome))
}

/// What each listed tag can do, from `/api/show`. A tag whose probe fails
/// keeps the capabilities already saved for it, so a transient miss never
/// turns a decision model back into a chat model.
async fn ollama_capabilities(
    database: &Database,
    target: &str,
    base_url: &str,
    tags: &[ollama_discovery::OllamaTag],
) -> HashMap<String, Vec<String>> {
    use futures::StreamExt;
    const MAX_CONCURRENT_PROBES: usize = 4;
    let saved: HashMap<String, Vec<String>> =
        build_view(database, target.to_string(), AgentType::Ollama)
            .await
            .map(|view| {
                view.models
                    .into_iter()
                    .map(|entry| (entry.model_id, entry.capabilities))
                    .collect()
            })
            .unwrap_or_default();
    let names: Vec<String> = tags.iter().map(|tag| tag.name.clone()).collect();
    let probed = futures::stream::iter(names)
        .map(|name| {
            let base = base_url.to_string();
            async move {
                let words = crate::agents::runner::ollama_model_profile(&base, &name)
                    .await
                    .and_then(|profile| profile.capabilities().map(<[String]>::to_vec));
                (name, words)
            }
        })
        .buffered(MAX_CONCURRENT_PROBES)
        .collect::<Vec<_>>()
        .await;
    probed
        .into_iter()
        .filter_map(|(name, words)| {
            let capabilities = match words {
                Some(words) => ollama_discovery::catalog_capabilities(&words),
                None => saved.get(&name)?.clone(),
            };
            Some((name, capabilities))
        })
        .collect()
}

/// Persist a successful provider catalogue for one named HTTP connection.
pub async fn reconcile_http_catalog(
    database: &Database,
    connection_id: &str,
    agent_type: AgentType,
    models: Vec<DiscoveredModel>,
) -> anyhow::Result<ModelCatalogView> {
    let runtime_target_id = db::http_runtime_target_id(connection_id);
    let target = runtime_target_id.clone();
    let at = agent_type.clone();
    database
        .with_conn(move |conn| db::reconcile_live(conn, &target, &at, &models))
        .await?;
    refresh_runtime_cache(database).await?;
    build_view(database, runtime_target_id, agent_type).await
}

pub async fn record_http_refresh_failure(
    database: &Database,
    connection_id: &str,
    agent_type: AgentType,
    reason: ModelUnavailableReason,
    detail: String,
) -> anyhow::Result<()> {
    let target = db::http_runtime_target_id(connection_id);
    database
        .with_conn(move |conn| {
            db::record_refresh_failure(conn, &target, &agent_type, reason, &detail)
        })
        .await
}

/// Build the current view from whatever is already persisted, without
/// running discovery. Cheap — used for repeated reads within the TTL window.
pub async fn build_view(
    db: &Database,
    runtime_target_id: String,
    agent_type: AgentType,
) -> anyhow::Result<ModelCatalogView> {
    let target = runtime_target_id.clone();
    let (models, log) = db
        .with_conn(move |conn| {
            let models = db::list_for_target(conn, &target)?;
            let log = db::get_refresh_log(conn, &target)?;
            Ok((models, log))
        })
        .await?;
    let last_live_success_at = log.as_ref().and_then(|l| l.last_live_success_at);
    let live_refresh_ok = log
        .as_ref()
        .is_some_and(|l| l.last_error_reason.is_none() && l.last_live_success_at.is_some());
    let stale = match last_live_success_at {
        Some(at) => {
            Utc::now()
                .signed_duration_since(at)
                .to_std()
                .unwrap_or_default()
                > LIVE_CATALOG_TTL
        }
        None => true,
    };
    let last_error_code = log
        .as_ref()
        .and_then(|l| l.last_error_detail.as_deref())
        .and_then(|detail| refresh_error_code(&agent_type, detail));
    Ok(ModelCatalogView {
        runtime_target_id,
        target_label: None,
        agent_type,
        models,
        live_refresh_ok,
        stale,
        last_live_success_at,
        last_attempt_at: log.as_ref().map(|l| l.last_attempt_at),
        last_error_reason: log.as_ref().and_then(|l| l.last_error_reason),
        last_error_code,
        last_error_detail: log.as_ref().and_then(|l| l.last_error_detail.clone()),
        alerts: Vec::new(),
        tier_verdicts: Vec::new(),
    })
}

// OpenCode multiplexes providers behind a single agent. A different provider
// can change both who receives the prompt and who bills for the request.
fn same_provider(missing: &CatalogModelEntry, replacement: &str) -> bool {
    if missing.agent_type != AgentType::OpenCode {
        return true;
    }
    let Some((provider, _)) = missing.model_id.split_once('/') else {
        return false;
    };
    !provider.is_empty()
        && replacement
            .split_once('/')
            .is_some_and(|(other, _)| other == provider)
}

fn live_replacement_for_entry(
    entries: &[CatalogModelEntry],
    missing: &CatalogModelEntry,
) -> Option<String> {
    let resolved = missing.resolved_model.as_deref()?;
    let alias_stem = missing.model_id.split_once('[').map(|(stem, _suffix)| stem);
    entries
        .iter()
        .filter(|candidate| {
            candidate.model_id != missing.model_id
                && candidate.provenance == ModelProvenance::Live
                && candidate.availability == ModelAvailability::Available
                && candidate.resolved_model.as_deref() == Some(resolved)
                && same_provider(missing, &candidate.model_id)
        })
        .min_by_key(|candidate| {
            (
                alias_stem != Some(candidate.model_id.as_str()),
                candidate.model_id == "default",
                candidate.model_id.clone(),
            )
        })
        .map(|candidate| candidate.model_id.clone())
}

fn available_chat_entry<'a>(
    entries: &'a [CatalogModelEntry],
    model_id: &str,
) -> Option<&'a CatalogModelEntry> {
    entries.iter().find(|entry| {
        entry.model_id == model_id
            && entry.availability == ModelAvailability::Available
            && crate::http_transport::entry_supports_capability(
                entry,
                crate::http_transport::CAPABILITY_CHAT,
            )
    })
}

fn tier_replacement_for_entry(
    entries: &[CatalogModelEntry],
    missing: &CatalogModelEntry,
    agent_type: &AgentType,
    selected_tier: ModelTier,
    model_tiers: Option<&ModelTiersConfig>,
) -> Option<(String, ModelTier)> {
    let equivalent_tier = missing.tier_assignment.unwrap_or(selected_tier);
    let configured =
        crate::agents::runner::configured_model_flag(agent_type, equivalent_tier, model_tiers);
    configured
        .as_deref()
        .filter(|candidate| *candidate != missing.model_id && same_provider(missing, candidate))
        .and_then(|candidate| available_chat_entry(entries, candidate))
        .or_else(|| {
            db::resolve_tier_entry(entries, equivalent_tier).filter(|candidate| {
                crate::http_transport::entry_supports_capability(
                    candidate,
                    crate::http_transport::CAPABILITY_CHAT,
                )
            })
        })
        .filter(|candidate| {
            candidate.model_id != missing.model_id && same_provider(missing, &candidate.model_id)
        })
        .or_else(|| {
            agent_default_for_tier(agent_type, equivalent_tier)
                .filter(|candidate| {
                    *candidate != missing.model_id && same_provider(missing, candidate)
                })
                .and_then(|candidate| available_chat_entry(entries, &candidate))
        })
        .map(|candidate| (candidate.model_id.clone(), equivalent_tier))
}

fn configured_tier_models(
    config: &ModelTiersConfig,
    agent_type: &AgentType,
) -> Vec<(ModelTier, String)> {
    let tier_config = match agent_type {
        AgentType::ClaudeCode => Some(&config.claude_code),
        AgentType::Codex => Some(&config.codex),
        AgentType::OpenCode => Some(&config.open_code),
        AgentType::GeminiCli => Some(&config.gemini_cli),
        AgentType::Kiro => Some(&config.kiro),
        AgentType::Vibe => Some(&config.vibe),
        AgentType::CopilotCli => Some(&config.copilot_cli),
        AgentType::Ollama => Some(&config.ollama),
        AgentType::LiteLlm => Some(&config.lite_llm),
        AgentType::Nvidia => Some(&config.nvidia),
        AgentType::Custom => None,
    };
    let Some(tier_config) = tier_config else {
        return Vec::new();
    };
    [
        (ModelTier::Economy, tier_config.economy.as_ref()),
        (ModelTier::Default, tier_config.default.as_ref()),
        (ModelTier::Reasoning, tier_config.reasoning.as_ref()),
    ]
    .into_iter()
    .filter_map(|(tier, model)| {
        model
            .filter(|model| !model.trim().is_empty())
            .map(|model| (tier, model.clone()))
    })
    .collect()
}

fn reference_runtime_target(agent_type: &AgentType, connection_id: Option<&str>) -> String {
    connection_id
        .map(db::http_runtime_target_id)
        .unwrap_or_else(|| db::agent_runtime_target_id(agent_type))
}

/// Attach warnings for persisted references to models that disappeared from
/// the latest successful catalogue. The warning is recalculated from current
/// workflow, tier and Quick Prompt state, so fixing the last reference clears
/// it without mutating catalogue history.
pub async fn populate_reference_alerts(
    database: &Database,
    config: &AppConfig,
    view: &mut ModelCatalogView,
) -> anyhow::Result<()> {
    if !view.models.iter().any(|entry| {
        entry.availability == ModelAvailability::Unavailable
            && entry.unavailable_reason == Some(ModelUnavailableReason::Disappeared)
    }) {
        view.alerts.clear();
        return Ok(());
    }
    let (workflows, quick_prompts) = database
        .with_read_conn(|conn| {
            Ok((
                crate::db::workflows::list_workflows(conn)?,
                crate::db::quick_prompts::list_quick_prompts(conn)?,
            ))
        })
        .await?;
    let tier_models = configured_tier_models(&config.agents.model_tiers, &view.agent_type);
    let mut alerts = Vec::new();

    for missing in view.models.iter().filter(|entry| {
        entry.availability == ModelAvailability::Unavailable
            && entry.unavailable_reason == Some(ModelUnavailableReason::Disappeared)
    }) {
        let mut references = Vec::new();
        for workflow in &workflows {
            for step in workflow.steps.iter().chain(&workflow.on_failure) {
                if !matches!(step.step_type, StepType::Agent | StepType::BatchQuickPrompt) {
                    continue;
                }
                let Some(settings) = step.agent_settings.as_ref() else {
                    continue;
                };
                if settings.model.as_deref() != Some(missing.model_id.as_str())
                    || reference_runtime_target(&step.agent, settings.connection_id.as_deref())
                        != view.runtime_target_id
                {
                    continue;
                }
                references.push(ModelCatalogReference {
                    kind: ModelCatalogReferenceKind::WorkflowStep,
                    resource_id: Some(workflow.id.clone()),
                    label: format!("{} · {}", workflow.name, step.name),
                });
            }
        }
        if view.runtime_target_id == db::agent_runtime_target_id(&view.agent_type) {
            for (tier, model) in &tier_models {
                if model == &missing.model_id {
                    references.push(ModelCatalogReference {
                        kind: ModelCatalogReferenceKind::ModelTier,
                        resource_id: None,
                        label: format!("{:?} · {tier:?}", view.agent_type),
                    });
                }
            }
        }
        for prompt in &quick_prompts {
            let Some(settings) = prompt.agent_settings.as_ref() else {
                continue;
            };
            let connection_id = settings
                .connection_id
                .as_deref()
                .or(prompt.connection_id.as_deref());
            if settings.model.as_deref() != Some(missing.model_id.as_str())
                || reference_runtime_target(&prompt.agent, connection_id) != view.runtime_target_id
            {
                continue;
            }
            references.push(ModelCatalogReference {
                kind: ModelCatalogReferenceKind::QuickPrompt,
                resource_id: Some(prompt.id.clone()),
                label: prompt.name.clone(),
            });
        }
        references.sort_by(|left, right| left.label.cmp(&right.label));
        if !references.is_empty() {
            alerts.push(ModelCatalogAlert {
                model_id: missing.model_id.clone(),
                replacement: live_replacement_for_entry(&view.models, missing),
                references,
            });
        }
    }
    alerts.sort_by(|left, right| left.model_id.cmp(&right.model_id));
    view.alerts = alerts;
    Ok(())
}

/// Serve the current snapshot, refreshing first when it is stale (or when
/// `force` requests an explicit recheck). Ollama only probes its HTTP endpoint
/// on a forced recheck; ordinary reads/preflight use its durable rows. Named
/// HTTP connections are refreshed by their connection test and, when stale,
/// before a launch (`uplink_state::refresh_stale_http_catalog`).
pub async fn refresh_if_stale(
    db: &Database,
    agent_type: AgentType,
    force: bool,
) -> anyhow::Result<ModelCatalogView> {
    let runtime_target_id = db::agent_runtime_target_id(&agent_type);
    if agent_type == AgentType::Ollama && force {
        let base = crate::api::ollama_health::resolve_base_url_pub(None);
        return refresh_ollama_catalog_at(db, &base)
            .await
            .map(|(view, _)| view);
    }
    if !is_catalog_managed(&agent_type) {
        return build_view(db, runtime_target_id, agent_type).await;
    }
    let requested_at = Utc::now();
    let _refresh_guard = db.lock_catalog_refresh(&runtime_target_id).await?;
    let target = runtime_target_id.clone();
    let log = db
        .with_conn(move |conn| db::get_refresh_log(conn, &target))
        .await?;
    let needs_refresh = match log {
        None => true,
        Some(log) => {
            log.last_attempt_at < requested_at
                && (force
                    || Utc::now()
                        .signed_duration_since(log.last_attempt_at)
                        .to_std()
                        .unwrap_or_default()
                        > LIVE_CATALOG_TTL)
        }
    };
    if needs_refresh {
        discover_and_reconcile(db, agent_type).await
    } else {
        build_view(db, runtime_target_id, agent_type).await
    }
}

fn recommended_action_for(reason: ModelUnavailableReason) -> &'static str {
    match reason {
        ModelUnavailableReason::CliMissing => "install_cli",
        ModelUnavailableReason::AuthRequired => "authenticate",
        ModelUnavailableReason::Timeout | ModelUnavailableReason::ProviderError => {
            "recheck_catalog"
        }
        ModelUnavailableReason::Disappeared => "choose_replacement",
        // The proxy lists it but refuses to serve it: only the operator can
        // pick another model (or fix the proxy), Kronn must not substitute one.
        ModelUnavailableReason::NotFound | ModelUnavailableReason::AccessDenied => {
            "choose_another_model"
        }
        ModelUnavailableReason::InvalidCatalog | ModelUnavailableReason::Unsupported => {
            "configure_manual_model"
        }
    }
}

/// The catalogue namespace of a legacy HTTP agent run without a connection:
/// its models are listed under the canonical connection it runs on, never
/// under the agent's own id, where a 404 would flag nothing.
pub async fn legacy_runtime_target_id(db: &Database, agent_type: &AgentType) -> Option<String> {
    let agent = agent_type.clone();
    match db
        .with_read_conn(move |conn| {
            crate::db::external_api_connections::legacy_connection_for_agent(conn, &agent)
        })
        .await
    {
        Ok(connection) => connection
            .map(|connection| crate::db::model_catalog::http_runtime_target_id(&connection.id)),
        Err(error) => {
            tracing::warn!("Unable to read the legacy connection of {agent_type:?}: {error}");
            None
        }
    }
}

/// The catalogue namespace a launch reads and writes: its named connection's,
/// else the canonical connection of a legacy HTTP agent, else the agent's own.
pub async fn launch_runtime_target_id(
    db: &Database,
    connection_id: Option<&str>,
    agent_type: &AgentType,
) -> String {
    if let Some(id) = connection_id.map(str::trim).filter(|id| !id.is_empty()) {
        return db::http_runtime_target_id(id);
    }
    legacy_runtime_target_id(db, agent_type)
        .await
        .unwrap_or_else(|| db::agent_runtime_target_id(agent_type))
}

/// KT-2058 — why the durable catalogue refuses `model_override` (or the tier's
/// own model) on `runtime_target_id`, for the workflow readiness check. What a
/// launch refuses for sure only: a CLI catalogue is read again by the launch,
/// which can bring a disappeared model back or replace it.
pub fn known_unavailable_model(
    conn: &rusqlite::Connection,
    runtime_target_id: &str,
    agent_type: &AgentType,
    tier: ModelTier,
    model_override: Option<&str>,
) -> anyhow::Result<Option<Box<CatalogPreflightFailure>>> {
    let entries = db::list_for_target(conn, runtime_target_id)?;
    let Some(model) = requested_model(agent_type, tier, model_override, None, &entries) else {
        return Ok(None);
    };
    let http = crate::agents::runner::is_http_chat_agent(agent_type);
    Ok(decide_model(
        agent_type,
        tier,
        runtime_target_id,
        model,
        None,
        &entries,
        None,
    )
    .err()
    .filter(|failure| {
        matches!(
            failure.reason,
            ModelUnavailableReason::NotFound | ModelUnavailableReason::AccessDenied
        ) || (http && failure.reason == ModelUnavailableReason::Disappeared)
    }))
}

/// Whether the refresh state of `runtime_target_id` takes part in the
/// decision: CLI families on their own target, and named HTTP targets.
fn refresh_state_applies(agent_type: &AgentType, runtime_target_id: &str) -> bool {
    (is_catalog_managed(agent_type) && runtime_target_id == db::agent_runtime_target_id(agent_type))
        || runtime_target_id.starts_with("http:")
}

/// The model a launch asks for: an explicit override or operator tier first,
/// then the durable tier assignment, including an unavailable one.
fn requested_model(
    agent_type: &AgentType,
    tier: ModelTier,
    model_override: Option<&str>,
    model_tiers: Option<&ModelTiersConfig>,
    entries: &[CatalogModelEntry],
) -> Option<String> {
    model_override
        .filter(|model| !model.trim().is_empty())
        .map(str::to_string)
        .or_else(|| crate::agents::runner::configured_model_flag(agent_type, tier, model_tiers))
        .or_else(|| {
            let http_default = crate::agents::runner::is_http_chat_agent(agent_type);
            entries
                .iter()
                .find(|entry| entry.tier_assignment == Some(tier))
                .or_else(|| {
                    http_default
                        .then(|| {
                            entries
                                .iter()
                                .find(|entry| entry.tier_assignment == Some(ModelTier::Default))
                        })
                        .flatten()
                })
                .map(|entry| entry.model_id.clone())
        })
}

/// Names the installed CLI and its version, when detection already read it.
fn installed_cli_label(agent_type: &AgentType) -> String {
    match crate::agents::cached_version(agent_type) {
        Some(version) => format!("the installed {agent_type:?} CLI v{version}"),
        None => format!("the installed {agent_type:?} CLI"),
    }
}

/// The one availability decision for a model on a runtime target. The launch
/// preflight, `agent_list`, `task_exec_prepare` and the tier pickers all call
/// it on the same durable rows; only the preflight refreshes them first.
pub fn decide_model(
    agent_type: &AgentType,
    tier: ModelTier,
    runtime_target_id: &str,
    model_id: String,
    model_tiers: Option<&ModelTiersConfig>,
    entries: &[CatalogModelEntry],
    refresh: Option<&ModelCatalogView>,
) -> Result<CatalogPreflightResolution, Box<CatalogPreflightFailure>> {
    let agent_type = agent_type.clone();
    let runtime_target_id = runtime_target_id.to_string();
    if let Some(view) = refresh {
        if let Some(reason) = view.last_error_reason.filter(|reason| {
            // Claude discovery is not an account-access check. A transient
            // probe failure does not invalidate an exact model still recorded
            // Available; keep the error visible and let execution authenticate.
            let retained_claude_model = agent_type == AgentType::ClaudeCode
                && matches!(
                    reason,
                    ModelUnavailableReason::Timeout | ModelUnavailableReason::ProviderError
                )
                && entries.iter().any(|entry| {
                    entry.runtime_target_id == runtime_target_id
                        && entry.model_id == model_id
                        && entry.availability == ModelAvailability::Available
                });
            !matches!(reason, ModelUnavailableReason::Unsupported) && !retained_claude_model
        }) {
            return Err(Box::new(CatalogPreflightFailure {
                runtime_target_id,
                agent_type,
                model_id: Some(model_id),
                reason,
                detail: view
                    .last_error_detail
                    .clone()
                    .unwrap_or_else(|| "the runtime catalog could not be refreshed".into()),
                detail_code: if view.last_error_detail.is_some() {
                    view.last_error_code.clone()
                } else {
                    Some(CatalogReasonCode::CatalogNotRefreshed)
                },
                last_checked_at: view.last_attempt_at.unwrap_or_else(Utc::now),
                recommended_action: recommended_action_for(reason).to_string(),
                replacement: None,
            }));
        }
    }
    match entries.iter().find(|entry| entry.model_id == model_id) {
        Some(entry) if entry.availability == ModelAvailability::Unavailable => {
            let reason = entry
                .unavailable_reason
                .unwrap_or(ModelUnavailableReason::Disappeared);
            let equivalent_tier = entry.tier_assignment.unwrap_or(tier);
            let replacement = (reason == ModelUnavailableReason::Disappeared)
                .then(|| live_replacement_for_entry(entries, entry))
                .flatten()
                .filter(|candidate| available_chat_entry(entries, candidate).is_some())
                .map(|model| {
                    (
                        model,
                        CatalogReplacementSource::ResolvedModel,
                        equivalent_tier,
                    )
                })
                .or_else(|| {
                    (reason == ModelUnavailableReason::Disappeared)
                        .then(|| {
                            tier_replacement_for_entry(
                                entries,
                                entry,
                                &agent_type,
                                tier,
                                model_tiers,
                            )
                        })
                        .flatten()
                        .map(|(model, tier)| {
                            (model, CatalogReplacementSource::EquivalentTier, tier)
                        })
                });
            if let Some((effective_model, replacement_source, equivalent_tier)) = replacement {
                let detail_code = match &entry.unavailable_detail {
                    Some(_) => entry.unavailable_code.clone(),
                    None => Some(CatalogReasonCode::ModelDisappeared {
                        model_id: model_id.clone(),
                    }),
                };
                let detail = entry.unavailable_detail.clone().unwrap_or_else(|| {
                    "this model disappeared from the latest live catalogue".into()
                });
                return Ok(CatalogPreflightResolution {
                    requested_model: Some(model_id.clone()),
                    effective_model: Some(effective_model.clone()),
                    notice: None,
                    notice_code: None,
                    warning: Some(CatalogPreflightWarning {
                        requested_model: model_id,
                        effective_model,
                        reason,
                        detail,
                        detail_code,
                        replacement_source,
                        equivalent_tier,
                    }),
                });
            }
            let (detail, detail_code) = if reason == ModelUnavailableReason::Disappeared {
                (
                    format!(
                        "model `{model_id}` disappeared and no available replacement exists for the {:?} tier on agent {:?}",
                        equivalent_tier, agent_type
                    ),
                    Some(CatalogReasonCode::ModelDisappearedNoReplacement {
                        model_id: model_id.clone(),
                        tier: equivalent_tier,
                        agent: crate::agents::runner::agent_settings_label(&agent_type)
                            .to_string(),
                    }),
                )
            } else {
                match &entry.unavailable_detail {
                    Some(detail) => (detail.clone(), entry.unavailable_code.clone()),
                    None => (
                        "this model is not currently available".into(),
                        Some(CatalogReasonCode::ModelUnavailable {
                            model_id: model_id.clone(),
                        }),
                    ),
                }
            };
            Err(Box::new(CatalogPreflightFailure {
                runtime_target_id,
                agent_type,
                model_id: Some(model_id),
                reason,
                detail,
                detail_code,
                last_checked_at: entry.last_checked_at,
                recommended_action: recommended_action_for(reason).to_string(),
                replacement: None,
            }))
        }
        // KT-545 DoD #3: a model the catalog positively tags with
        // capabilities that exclude chat (e.g. an image/video-only entry)
        // is refused here, before any request reaches the provider — never
        // just silently sent to the wrong endpoint. An entry with no
        // recorded capabilities is unaffected (see `entry_supports_capability`).
        Some(entry)
            if !crate::http_transport::entry_supports_capability(
                entry,
                crate::http_transport::CAPABILITY_CHAT,
            ) =>
        {
            Err(Box::new(CatalogPreflightFailure {
                runtime_target_id,
                agent_type,
                model_id: Some(model_id),
                reason: ModelUnavailableReason::Unsupported,
                detail: format!(
                    "model `{}` does not support chat (catalog capabilities: {})",
                    entry.model_id,
                    entry.capabilities.join(", ")
                ),
                detail_code: Some(CatalogReasonCode::ModelNotChat {
                    model_id: entry.model_id.clone(),
                    capabilities: entry.capabilities.clone(),
                }),
                last_checked_at: entry.last_checked_at,
                recommended_action: recommended_action_for(ModelUnavailableReason::Unsupported)
                    .to_string(),
                replacement: None,
            }))
        }
        entry => Ok(CatalogPreflightResolution {
            notice_code: entry
                .filter(|entry| entry.listing == CatalogListing::NotListed)
                .map(|_| CatalogReasonCode::ModelNotListed {
                    model_id: model_id.clone(),
                    agent: crate::agents::runner::agent_settings_label(&agent_type).to_string(),
                    version: crate::agents::cached_version(&agent_type),
                }),
            notice: entry
                .filter(|entry| entry.listing == CatalogListing::NotListed)
                .map(|_| {
                    format!(
                        "model `{model_id}` is not in the complete model list reported by {}. That list does not prove access either way, so the run will still try this model",
                        installed_cli_label(&agent_type)
                    )
                }),
            requested_model: Some(model_id.clone()),
            effective_model: Some(model_id),
            warning: None,
        }),
    }
}

/// Resolves the target and the requested model from durable rows. `Ok(None)`
/// means no model is configured: the runtime's own default applies.
async fn requested_launch_model(
    db: &Database,
    runtime_target_id: Option<&str>,
    agent_type: &AgentType,
    tier: ModelTier,
    model_override: Option<&str>,
    model_tiers: Option<&ModelTiersConfig>,
) -> Result<Option<(String, String)>, Box<CatalogPreflightFailure>> {
    let runtime_target_id = runtime_target_id
        .map(str::to_string)
        .unwrap_or_else(|| db::agent_runtime_target_id(agent_type));
    let target = runtime_target_id.clone();
    let entries = db
        .with_read_conn(move |conn| db::list_for_target(conn, &target))
        .await
        .map_err(|error| {
            Box::new(CatalogPreflightFailure {
                runtime_target_id: runtime_target_id.clone(),
                agent_type: agent_type.clone(),
                model_id: None,
                reason: ModelUnavailableReason::ProviderError,
                detail: format!("catalog assignment lookup failed: {error}"),
                detail_code: Some(CatalogReasonCode::CatalogLookupFailed {
                    detail: error.to_string(),
                }),
                last_checked_at: Utc::now(),
                recommended_action: "recheck_catalog".into(),
                replacement: None,
            })
        })?;
    Ok(
        requested_model(agent_type, tier, model_override, model_tiers, &entries)
            .map(|model| (runtime_target_id, model)),
    )
}

async fn durable_entries(db: &Database, runtime_target_id: &str) -> Vec<CatalogModelEntry> {
    let target = runtime_target_id.to_string();
    db.with_read_conn(move |conn| db::list_for_target(conn, &target))
        .await
        .unwrap_or_default()
}

/// Catalog-driven proactive preflight for one launch target. A disappeared
/// identity resolves to a same-agent replacement when possible, while every
/// other positive incompatibility remains a refusal. Unknown identities still
/// pass through unchanged. HTTP targets read their own durable identity but
/// never trigger CLI discovery here; reachability remains owned by their
/// transport preflight.
pub async fn preflight_resolve(
    db: &Database,
    runtime_target_id: Option<&str>,
    agent_type: AgentType,
    tier: ModelTier,
    model_override: Option<&str>,
    model_tiers: Option<&ModelTiersConfig>,
) -> Result<CatalogPreflightResolution, Box<CatalogPreflightFailure>> {
    let Some((runtime_target_id, model_id)) = requested_launch_model(
        db,
        runtime_target_id,
        &agent_type,
        tier,
        model_override,
        model_tiers,
    )
    .await?
    else {
        return Ok(CatalogPreflightResolution {
            requested_model: None,
            effective_model: None,
            warning: None,
            notice: None,
            notice_code: None,
        });
    };

    // A launch is a freshness trigger, not a blind read. CLI discovery is
    // bounded by `DISCOVERY_TIMEOUT`; a stale HTTP target was read again by the
    // caller (`uplink_state::refresh_stale_http_catalog`), which holds the key.
    let refresh_view = if is_catalog_managed(&agent_type)
        && runtime_target_id == db::agent_runtime_target_id(&agent_type)
    {
        match refresh_if_stale(db, agent_type.clone(), false).await {
            Ok(view) => Some(view),
            Err(error) => {
                return Err(Box::new(CatalogPreflightFailure {
                    runtime_target_id,
                    agent_type,
                    model_id: Some(model_id),
                    reason: ModelUnavailableReason::ProviderError,
                    detail: format!("catalog refresh failed: {error}"),
                    detail_code: Some(CatalogReasonCode::CatalogRefreshFailed {
                        detail: error.to_string(),
                    }),
                    last_checked_at: Utc::now(),
                    recommended_action: "recheck_catalog".into(),
                    replacement: None,
                }));
            }
        }
    } else if runtime_target_id.starts_with("http:") {
        build_view(db, runtime_target_id.clone(), agent_type.clone())
            .await
            .ok()
    } else {
        None
    };
    let entries = durable_entries(db, &runtime_target_id).await;
    decide_model(
        &agent_type,
        tier,
        &runtime_target_id,
        model_id,
        model_tiers,
        &entries,
        refresh_view.as_ref(),
    )
}

/// The preflight's verdict on the durable catalogue, without running
/// discovery: what `agent_list`, `task_exec_prepare` and the pickers show.
pub async fn launch_verdict(
    db: &Database,
    runtime_target_id: Option<&str>,
    agent_type: AgentType,
    tier: ModelTier,
    model_override: Option<&str>,
    model_tiers: Option<&ModelTiersConfig>,
) -> Result<CatalogPreflightResolution, Box<CatalogPreflightFailure>> {
    let Some((runtime_target_id, model_id)) = requested_launch_model(
        db,
        runtime_target_id,
        &agent_type,
        tier,
        model_override,
        model_tiers,
    )
    .await?
    else {
        return Ok(CatalogPreflightResolution {
            requested_model: None,
            effective_model: None,
            warning: None,
            notice: None,
            notice_code: None,
        });
    };
    let view = if refresh_state_applies(&agent_type, &runtime_target_id) {
        build_view(db, runtime_target_id.clone(), agent_type.clone())
            .await
            .ok()
    } else {
        None
    };
    let entries = match view.as_ref() {
        Some(view) => view.models.clone(),
        None => durable_entries(db, &runtime_target_id).await,
    };
    decide_model(
        &agent_type,
        tier,
        &runtime_target_id,
        model_id,
        model_tiers,
        &entries,
        view.as_ref(),
    )
}

/// What refuses every model of the agent, the runtime's default included: its
/// CLI is missing, or the native agent is not enabled. Other refresh errors
/// concern a model, and a tier without one is left to the launch.
fn runtime_refusal(view: &ModelCatalogView) -> Option<Box<CatalogPreflightFailure>> {
    let reason = view.last_error_reason?;
    let native_not_enabled = matches!(
        view.last_error_code,
        Some(CatalogReasonCode::NativeFullAccessRequired { .. })
    );
    if reason != ModelUnavailableReason::CliMissing && !native_not_enabled {
        return None;
    }
    Some(Box::new(CatalogPreflightFailure {
        runtime_target_id: view.runtime_target_id.clone(),
        agent_type: view.agent_type.clone(),
        model_id: None,
        reason,
        detail: view
            .last_error_detail
            .clone()
            .unwrap_or_else(|| "the runtime catalog could not be refreshed".into()),
        detail_code: view.last_error_code.clone(),
        last_checked_at: view.last_attempt_at.unwrap_or_else(Utc::now),
        recommended_action: recommended_action_for(reason).to_string(),
        replacement: None,
    }))
}

/// KT-2323 — whether the agent itself can start here, by the launch's own rules:
/// installed or runnable, not turned off, and a native agent enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentStart {
    Ready,
    NotInstalled,
    TurnedOff,
    NativeNotEnabled,
}

/// The refusal every tier of an agent that cannot start shares, model or not.
fn start_refusal(
    view: &ModelCatalogView,
    start: AgentStart,
) -> Option<Box<CatalogPreflightFailure>> {
    let agent = crate::agents::runner::agent_settings_label(&view.agent_type).to_string();
    let (reason, detail, code) = match start {
        AgentStart::Ready => return None,
        AgentStart::NotInstalled => (
            ModelUnavailableReason::CliMissing,
            format!("{agent} is not installed or not set up on this machine"),
            CatalogReasonCode::AgentCliMissing { agent },
        ),
        AgentStart::TurnedOff => (
            ModelUnavailableReason::ProviderError,
            format!("{agent} is turned off in Settings › Agents and models"),
            CatalogReasonCode::AgentTurnedOff { agent },
        ),
        AgentStart::NativeNotEnabled => (
            ModelUnavailableReason::ProviderError,
            crate::agents::runner::native_full_access_refusal(&view.agent_type),
            CatalogReasonCode::NativeFullAccessRequired { agent },
        ),
    };
    Some(Box::new(CatalogPreflightFailure {
        runtime_target_id: view.runtime_target_id.clone(),
        agent_type: view.agent_type.clone(),
        model_id: None,
        reason,
        detail,
        detail_code: Some(code),
        last_checked_at: Utc::now(),
        recommended_action: recommended_action_for(reason).to_string(),
        replacement: None,
    }))
}

/// Same decision for each tier of an agent's own target, from a view already
/// read, so the launch-card pickers never re-derive it. An agent that cannot
/// start (`start`) refuses every tier, as its launch would.
pub fn populate_tier_verdicts(
    view: &mut ModelCatalogView,
    model_tiers: &ModelTiersConfig,
    start: AgentStart,
) {
    if view.runtime_target_id != db::agent_runtime_target_id(&view.agent_type) {
        view.tier_verdicts.clear();
        return;
    }
    let refresh = refresh_state_applies(&view.agent_type, &view.runtime_target_id);
    let start_refusal = start_refusal(view, start);
    let runtime_refusal = start_refusal
        .clone()
        .or_else(|| refresh.then(|| runtime_refusal(view)).flatten());
    view.tier_verdicts = [ModelTier::Economy, ModelTier::Default, ModelTier::Reasoning]
        .into_iter()
        .map(|tier| {
            let Some(model_id) = requested_model(
                &view.agent_type,
                tier,
                None,
                Some(model_tiers),
                &view.models,
            ) else {
                // KT-2323 — the runtime's own default cannot start either.
                let decision = runtime_refusal.clone().map_or(Ok(None), Err);
                return CatalogTierVerdict::from_decision(tier, None, decision);
            };
            let decision = match &start_refusal {
                Some(refusal) => Err(Box::new(CatalogPreflightFailure {
                    model_id: Some(model_id.clone()),
                    ..(**refusal).clone()
                })),
                None => decide_model(
                    &view.agent_type,
                    tier,
                    &view.runtime_target_id,
                    model_id.clone(),
                    Some(model_tiers),
                    &view.models,
                    refresh.then_some(&*view),
                ),
            };
            CatalogTierVerdict::from_decision(tier, Some(model_id), decision.map(Some))
        })
        .collect();
}

/// One line for `last_error`: the refused model and reason come first, since
/// compact status views clip the end.
pub fn preflight_refusal_diagnostic(failure: &CatalogPreflightFailure) -> String {
    let reason = serde_json::to_value(failure.reason)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("{:?}", failure.reason));
    format!(
        "model catalogue preflight refused `{}` on {:?} ({reason}): {}; next: {}",
        failure.model_id.as_deref().unwrap_or("runtime default"),
        failure.agent_type,
        failure.detail,
        failure.recommended_action,
    )
}

const CODEX_NEWER_VERSION_REFUSAL: &str = "model requires a newer version of Codex";

/// Codex's refusal of a model as too recent tells the user to upgrade, which
/// may already be done. Keep that constraint, name the model and qualify the
/// versions Kronn knows, without claiming which one this run used.
pub fn codex_model_refusal_message(raw: &str) -> Option<String> {
    let installed = crate::agents::cached_version(&AgentType::Codex);
    let latest = crate::core::versions::agent_status(&AgentType::Codex).latest;
    codex_model_refusal_message_with(raw, installed.as_deref(), latest.as_deref())
}

fn codex_model_refusal_message_with(
    raw: &str,
    installed: Option<&str>,
    latest: Option<&str>,
) -> Option<String> {
    let at = raw.find(CODEX_NEWER_VERSION_REFUSAL)?;
    let model = raw[..at]
        .rsplit('\'')
        .nth(1)
        .filter(|model| !model.trim().is_empty())
        .unwrap_or("the selected model");
    let versions = match (installed, latest) {
        (Some(installed), Some(latest)) => {
            format!("Kronn detected Codex CLI v{installed}; the latest known release is v{latest}")
        }
        (Some(installed), None) => {
            format!("Kronn detected Codex CLI v{installed}; the latest release is not known")
        }
        (None, Some(latest)) => format!(
            "Kronn did not detect the Codex CLI version; the latest known release is v{latest}"
        ),
        (None, None) => "Kronn did not detect the Codex CLI version".to_string(),
    };
    Some(format!(
        "Codex refused model `{model}`: the provider says it requires a newer version of Codex. {versions}. Check in Settings › Agents and models which Codex binary Kronn launches and update it if needed, or choose a model listed for Codex in Settings › Agents and models."
    ))
}

/// Compatibility helper for launch surfaces that only need a blocking
/// verdict. Callers that dispatch a model must use [`preflight_resolve`] so a
/// non-blocking replacement reaches the actual runtime.
pub async fn preflight_check(
    db: &Database,
    runtime_target_id: Option<&str>,
    agent_type: AgentType,
    tier: ModelTier,
    model_override: Option<&str>,
    model_tiers: Option<&ModelTiersConfig>,
) -> Option<CatalogPreflightFailure> {
    preflight_resolve(
        db,
        runtime_target_id,
        agent_type,
        tier,
        model_override,
        model_tiers,
    )
    .await
    .err()
    .map(|failure| *failure)
}

#[cfg(all(test, feature = "full-tests"))]
mod reason_code_tests;

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::db::model_catalog as db;
    use crate::models::{ModelProvenance, UpsertManualModelRequest};

    fn test_db() -> Database {
        Database::open_in_memory().unwrap()
    }

    fn fable() -> DiscoveredModel {
        DiscoveredModel {
            model_id: "claude-fable-5-1[1m]".into(),
            display_name: "Fable".into(),
            resolved_model: Some("claude-fable-5-1".into()),
            description: Some("Long-context Fable".into()),
            capabilities: vec!["chat".into()],
            reasoning_modes: vec!["low".into(), "max".into()],
            default_reasoning_mode: None,
        }
    }

    #[tokio::test]
    async fn overlapping_forced_refreshes_share_one_attempt_but_an_explicit_later_recheck_runs() {
        let db = test_db();
        TEST_DISCOVERY_CALLS
            .scope(
                std::cell::Cell::new(0),
                TEST_DISCOVERY.scope(DiscoveryOutcome::Live(vec![fable()]), async {
                    let guard = db.lock_catalog_refresh("agent:claude-code").await.unwrap();
                    let mut left =
                        std::pin::pin!(refresh_if_stale(&db, AgentType::ClaudeCode, true));
                    let mut right =
                        std::pin::pin!(refresh_if_stale(&db, AgentType::ClaudeCode, true));
                    assert!(futures::poll!(left.as_mut()).is_pending());
                    assert!(futures::poll!(right.as_mut()).is_pending());
                    drop(guard);
                    let (left, right) = tokio::join!(left, right);
                    assert_eq!(left.unwrap().models[0].model_id, fable().model_id);
                    assert_eq!(right.unwrap().models[0].model_id, fable().model_id);
                    assert_eq!(TEST_DISCOVERY_CALLS.with(std::cell::Cell::get), 1);
                    refresh_if_stale(&db, AgentType::ClaudeCode, false)
                        .await
                        .unwrap();
                    assert_eq!(
                        TEST_DISCOVERY_CALLS.with(std::cell::Cell::get),
                        1,
                        "fresh cache is reused"
                    );
                    refresh_if_stale(&db, AgentType::ClaudeCode, true)
                        .await
                        .unwrap();
                    assert_eq!(
                        TEST_DISCOVERY_CALLS.with(std::cell::Cell::get),
                        2,
                        "later force is not a cached promise"
                    );
                }),
            )
            .await;
    }

    #[tokio::test]
    async fn claude_refresh_preserves_manual_tiers_http_namespace_and_last_good_on_failure() {
        let database = test_db();
        database
            .with_conn(|conn| {
                db::insert_migrated_seed(
                    conn,
                    &AgentType::ClaudeCode,
                    "opus",
                    "My Opus",
                    Some(ModelTier::Reasoning),
                    &["chat".into()],
                    &[],
                )?;
                db::reconcile_live(
                    conn,
                    "http:claude-api",
                    &AgentType::ClaudeCode,
                    &[DiscoveredModel {
                        model_id: "claude-fable-5-1".into(),
                        ..fable()
                    }],
                )
            })
            .await
            .unwrap();
        let live = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Live(vec![fable()]),
                refresh_if_stale(&database, AgentType::ClaudeCode, true),
            )
            .await
            .unwrap();
        assert!(live.live_refresh_ok);
        assert_eq!(
            live.models
                .iter()
                .find(|model| model.model_id == "opus")
                .unwrap()
                .tier_assignment,
            Some(ModelTier::Reasoning)
        );
        assert_eq!(
            live.models
                .iter()
                .find(|model| model.model_id == fable().model_id)
                .unwrap()
                .tier_assignment,
            None
        );
        let failed = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Timeout,
                refresh_if_stale(&database, AgentType::ClaudeCode, true),
            )
            .await
            .unwrap();
        assert!(!failed.live_refresh_ok);
        assert_eq!(
            failed.last_error_reason,
            Some(ModelUnavailableReason::Timeout)
        );
        assert_eq!(failed.last_live_success_at, live.last_live_success_at);
        assert_eq!(
            failed
                .models
                .iter()
                .find(|model| model.model_id == fable().model_id)
                .unwrap()
                .availability,
            ModelAvailability::Available
        );
        let cached = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Live(vec![]),
                refresh_if_stale(&database, AgentType::ClaudeCode, false),
            )
            .await
            .unwrap();
        assert_eq!(
            cached.last_attempt_at, failed.last_attempt_at,
            "failed attempts have a retry cooldown"
        );
        let absent = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Live(vec![]),
                refresh_if_stale(&database, AgentType::ClaudeCode, true),
            )
            .await
            .unwrap();
        assert_eq!(
            absent
                .models
                .iter()
                .find(|model| model.model_id == fable().model_id)
                .unwrap()
                .availability,
            ModelAvailability::Unavailable
        );
        assert_eq!(
            absent
                .models
                .iter()
                .find(|model| model.model_id == "opus")
                .unwrap()
                .availability,
            ModelAvailability::Available
        );
        let returned = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Live(vec![fable()]),
                refresh_if_stale(&database, AgentType::ClaudeCode, true),
            )
            .await
            .unwrap();
        assert_eq!(
            returned
                .models
                .iter()
                .find(|model| model.model_id == fable().model_id)
                .unwrap()
                .availability,
            ModelAvailability::Available
        );
        let http = build_view(&database, "http:claude-api".into(), AgentType::ClaudeCode)
            .await
            .unwrap();
        assert_eq!(http.models.len(), 1);
        assert_eq!(http.models[0].model_id, "claude-fable-5-1");
        assert!(http.live_refresh_ok);
    }

    #[test]
    fn is_catalog_managed_covers_exactly_the_dod_runtimes() {
        for agent in [
            AgentType::ClaudeCode,
            AgentType::Codex,
            AgentType::OpenCode,
            AgentType::GeminiCli,
            AgentType::Kiro,
            AgentType::CopilotCli,
            AgentType::Vibe,
        ] {
            assert!(
                is_catalog_managed(&agent),
                "{agent:?} must be catalog-managed"
            );
        }
        for agent in [
            AgentType::Ollama,
            AgentType::LiteLlm,
            AgentType::Nvidia,
            AgentType::Custom,
        ] {
            assert!(
                !is_catalog_managed(&agent),
                "{agent:?} must stay out of scope"
            );
        }
    }

    /// KT-543 — a model discovered over ACP feeds the tiers, and its
    /// disappearance takes the tier with it rather than serving a stale id.
    #[tokio::test]
    async fn a_tier_follows_its_model_out_of_the_catalogue_and_back() {
        let db = test_db();
        let target = db::agent_runtime_target_id(&AgentType::OpenCode);
        let request = UpsertManualModelRequest {
            runtime_target_id: target.clone(),
            agent_type: AgentType::OpenCode,
            model_id: "zen/coder".into(),
            display_name: "Zen Coder".into(),
            capabilities: vec!["chat".into()],
            reasoning_modes: vec!["high".into()],
            default_reasoning_mode: Some("high".into()),
            tier_assignment: Some(ModelTier::Reasoning),
            cost_hint: None,
            privacy_note: None,
        };
        db.with_conn(move |conn| {
            db::create_manual(conn, &request)?;
            Ok(())
        })
        .await
        .unwrap();
        refresh_runtime_cache(&db).await.unwrap();
        assert_eq!(
            assigned_model_for_agent(&AgentType::OpenCode, ModelTier::Reasoning).as_deref(),
            Some("zen/coder"),
        );

        // The provider stops listing it. The row is NEVER deleted — the
        // operator's assignment and the audit trail survive — but the tier
        // must stop resolving, because dispatching a model the runtime no
        // longer serves fails after the request left.
        let gone = target.clone();
        db.with_conn(move |conn| {
            db::mark_unavailable(
                conn,
                &gone,
                "zen/coder",
                ModelUnavailableReason::Unsupported,
                Some("absent from the live catalogue"),
            )?;
            Ok(())
        })
        .await
        .unwrap();
        refresh_runtime_cache(&db).await.unwrap();
        assert_eq!(
            assigned_model_for_agent(&AgentType::OpenCode, ModelTier::Reasoning),
            None,
            "an unavailable model must not keep answering for its tier",
        );

        // Reappearing under the same canonical identity restores the tier by
        // itself: the assignment was never lost, only suspended.
        let back = target.clone();
        db.with_conn(move |conn| {
            db::mark_available(conn, &back, "zen/coder")?;
            Ok(())
        })
        .await
        .unwrap();
        refresh_runtime_cache(&db).await.unwrap();
        assert_eq!(
            assigned_model_for_agent(&AgentType::OpenCode, ModelTier::Reasoning).as_deref(),
            Some("zen/coder"),
        );
    }

    #[tokio::test]
    async fn preflight_check_passes_for_out_of_scope_runtime() {
        let db = test_db();
        let failure =
            preflight_check(&db, None, AgentType::Ollama, ModelTier::Default, None, None).await;
        assert!(failure.is_none());
    }

    #[tokio::test]
    async fn preflight_check_passes_when_identity_unknown() {
        let db = test_db();
        db.with_conn(|conn| {
            db::reconcile_live(
                conn,
                &db::agent_runtime_target_id(&AgentType::Codex),
                &AgentType::Codex,
                &[DiscoveredModel {
                    model_id: "some-other-model".into(),
                    display_name: "Some other model".into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec!["chat".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                }],
            )
        })
        .await
        .unwrap();
        let failure =
            preflight_check(&db, None, AgentType::Codex, ModelTier::Economy, None, None).await;
        // No configured or assigned identity is not an unavailable identity.
        assert!(failure.is_none());
    }

    #[tokio::test]
    async fn preflight_of_a_never_checked_target_performs_a_bounded_refresh() {
        let db = test_db();
        let target = db::agent_runtime_target_id(&AgentType::ClaudeCode);
        assert!(db
            .with_conn({
                let target = target.clone();
                move |conn| db::get_refresh_log(conn, &target)
            })
            .await
            .unwrap()
            .is_none());

        // For an explicitly selected model, preflight must record the bounded
        // discovery decision even when this runtime has no live discovery.
        let failure = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Unsupported,
                preflight_check(
                    &db,
                    None,
                    AgentType::ClaudeCode,
                    ModelTier::Default,
                    Some("operator-claude-model"),
                    None,
                ),
            )
            .await;
        assert!(
            failure.is_none(),
            "unsupported live discovery keeps fallbacks usable"
        );
        let log = db
            .with_conn(move |conn| db::get_refresh_log(conn, &target))
            .await
            .unwrap()
            .expect("preflight must record its refresh attempt");
        assert_eq!(
            log.last_error_reason,
            Some(ModelUnavailableReason::Unsupported)
        );
    }

    /// A local Ollama stand-in: `/api/tags` lists `tags`, `/api/show` answers
    /// each model's capability words, or HTTP 500 when `show_fails`.
    async fn mock_ollama_catalog(
        tags: &'static [&'static str],
        capabilities: HashMap<&'static str, Vec<&'static str>>,
        show_fails: bool,
    ) -> (String, tokio::task::JoinHandle<()>) {
        use axum::{routing::get, routing::post, Json, Router};
        let listing = serde_json::json!({
            "models": tags.iter().map(|name| serde_json::json!({
                "name": name, "size": 1, "modified_at": "2026-10-19T10:00:00Z"
            })).collect::<Vec<_>>()
        });
        let app = Router::new()
            .route("/api/tags", get(move || async move { Json(listing) }))
            .route(
                "/api/show",
                post(move |Json(body): Json<serde_json::Value>| {
                    let words = capabilities
                        .get(body["model"].as_str().unwrap_or_default())
                        .cloned()
                        .unwrap_or_default();
                    async move {
                        if show_fails {
                            Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR)
                        } else {
                            Ok(Json(serde_json::json!({ "capabilities": words })))
                        }
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        (format!("http://{address}"), server)
    }

    /// KT-1366 — an Ollama decision model (`/api/show` lists `decision`, not
    /// `completion`) lands in the catalogue without `chat`, so a chat launch on
    /// it is refused while a chat model next to it still passes. A later
    /// refresh whose probe fails keeps what was saved instead of reverting the
    /// decision model to `chat`. Needs a local socket for the mock server.
    #[tokio::test]
    async fn an_ollama_decision_model_is_catalogued_without_chat_and_refused_for_chat() {
        let db = test_db();
        let (base, server) = mock_ollama_catalog(
            &["clef-flash:9b", "qwen3:8b", "x/flux2-klein:4b", "plain:1b"],
            HashMap::from([
                ("clef-flash:9b", vec!["decision", "vision"]),
                ("qwen3:8b", vec!["completion", "tools"]),
                ("x/flux2-klein:4b", vec!["image"]),
                ("plain:1b", vec!["completion"]),
            ]),
            false,
        )
        .await;
        let (view, outcome) = refresh_ollama_catalog_at(&db, &base).await.unwrap();
        server.abort();
        assert!(outcome.is_ok());
        let capabilities_of = |view: &ModelCatalogView, model: &str| {
            view.models
                .iter()
                .find(|entry| entry.model_id == model)
                .map(|entry| entry.capabilities.clone())
                .unwrap_or_else(|| panic!("{model} is catalogued"))
        };
        assert_eq!(
            capabilities_of(&view, "clef-flash:9b"),
            vec!["decision", "vision"]
        );
        assert_eq!(capabilities_of(&view, "qwen3:8b"), vec!["chat", "tools"]);
        assert_eq!(capabilities_of(&view, "x/flux2-klein:4b"), vec!["image"]);
        assert_eq!(capabilities_of(&view, "plain:1b"), vec!["chat", "no-tools"]);
        assert!(preflight_check(
            &db,
            None,
            AgentType::Ollama,
            ModelTier::Default,
            Some("x/flux2-klein:4b"),
            None,
        )
        .await
        .is_some_and(|failure| failure.reason == ModelUnavailableReason::Unsupported));

        let refused = preflight_check(
            &db,
            None,
            AgentType::Ollama,
            ModelTier::Default,
            Some("clef-flash:9b"),
            None,
        )
        .await
        .expect("a decision-only Ollama model must refuse a chat launch");
        assert_eq!(refused.reason, ModelUnavailableReason::Unsupported);
        assert!(refused.detail.contains("does not support chat"));
        assert!(preflight_check(
            &db,
            None,
            AgentType::Ollama,
            ModelTier::Default,
            Some("qwen3:8b"),
            None,
        )
        .await
        .is_none());

        // Another endpoint, so the per-process profile cache cannot answer.
        let (failing, server) =
            mock_ollama_catalog(&["clef-flash:9b", "qwen3:8b"], HashMap::new(), true).await;
        let (view, _) = refresh_ollama_catalog_at(&db, &failing).await.unwrap();
        server.abort();
        assert_eq!(
            capabilities_of(&view, "clef-flash:9b"),
            vec!["decision", "vision"]
        );
        assert_eq!(capabilities_of(&view, "qwen3:8b"), vec!["chat", "tools"]);
    }

    /// KT-1600 — the runtime projection keeps three answers apart: a model
    /// listed with `tools`, one listed as chat without it, and one whose
    /// capabilities were never read (a row saved before `tools` was recorded,
    /// or a probe that failed), which stays unknown rather than becoming a "no".
    #[tokio::test]
    #[serial_test::serial(tool_support)]
    async fn the_runtime_projection_tells_no_tools_from_not_yet_known() {
        let db = test_db();
        let (base, server) = mock_ollama_catalog(
            &["qwen3:8b", "plain:1b"],
            HashMap::from([
                ("qwen3:8b", vec!["completion", "tools"]),
                ("plain:1b", vec!["completion"]),
            ]),
            false,
        )
        .await;
        let (_, outcome) = refresh_ollama_catalog_at(&db, &base).await.unwrap();
        server.abort();
        assert!(outcome.is_ok());
        assert_eq!(
            model_tool_support(&AgentType::Ollama, "qwen3:8b"),
            Some(true)
        );
        assert_eq!(
            model_tool_support(&AgentType::Ollama, "plain:1b"),
            Some(false)
        );
        assert_eq!(model_tool_support(&AgentType::Ollama, "absent:1b"), None);

        // A catalogue whose probes all fail and that saved nothing for a tag:
        // the tag stays a plain chat model with no tool verdict either way.
        let db = test_db();
        let (failing, server) = mock_ollama_catalog(&["legacy:7b"], HashMap::new(), true).await;
        let (_, outcome) = refresh_ollama_catalog_at(&db, &failing).await.unwrap();
        server.abort();
        assert!(outcome.is_ok());
        assert_eq!(model_tool_support(&AgentType::Ollama, "legacy:7b"), None);
        assert_eq!(model_tool_support(&AgentType::Ollama, "qwen3:8b"), None);
    }

    #[tokio::test]
    async fn preflight_check_blocks_chat_incompatible_model() {
        // KT-545 DoD #3: a named HTTP connection whose catalog marks a model
        // video/image-only must never reach the chat codec.
        let db = test_db();
        db.with_conn(|conn| {
            db::reconcile_live(
                conn,
                "http:connection-a",
                &AgentType::Custom,
                &[DiscoveredModel {
                    model_id: "seedance-2.0-mini".into(),
                    display_name: "Seedance 2.0 mini".into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec!["video".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                }],
            )
        })
        .await
        .unwrap();

        let failure = preflight_check(
            &db,
            Some("http:connection-a"),
            AgentType::Custom,
            ModelTier::Default,
            Some("seedance-2.0-mini"),
            None,
        )
        .await
        .expect("a video-only catalog entry must refuse a chat launch");
        assert_eq!(failure.reason, ModelUnavailableReason::Unsupported);
        assert_eq!(failure.recommended_action, "configure_manual_model");
        assert!(failure.detail.contains("does not support chat"));
        assert!(failure.detail.contains("video"));
    }

    #[tokio::test]
    async fn preflight_check_passes_chat_tagged_model_on_a_connection() {
        let db = test_db();
        db.with_conn(|conn| {
            db::reconcile_live(
                conn,
                "http:connection-a",
                &AgentType::Custom,
                &[DiscoveredModel {
                    model_id: "llama-3.3-70b".into(),
                    display_name: "Llama 3.3 70B".into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec!["chat".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                }],
            )
        })
        .await
        .unwrap();

        let failure = preflight_check(
            &db,
            Some("http:connection-a"),
            AgentType::Custom,
            ModelTier::Default,
            Some("llama-3.3-70b"),
            None,
        )
        .await;
        assert!(failure.is_none());
    }

    #[tokio::test]
    async fn an_ollama_listing_without_the_seeded_tier_model_makes_the_tier_unlaunchable() {
        // KT-2318 — a fresh install seeds qwen3:8b; Ollama lists only what is
        // pulled, so its absence refutes the seed and the tier asks for another.
        let db = test_db();
        let target = db::agent_runtime_target_id(&AgentType::Ollama);
        let listing = |model_id: &str| DiscoveredModel {
            model_id: model_id.into(),
            display_name: model_id.into(),
            resolved_model: None,
            description: None,
            capabilities: vec!["chat".into()],
            reasoning_modes: vec![],
            default_reasoning_mode: None,
        };
        let (gemma, qwen) = (listing("gemma3:12b"), listing("qwen3:8b"));
        let target_for_seed = target.clone();
        db.with_conn(move |conn| {
            db::insert_migrated_seed(
                conn,
                &AgentType::Ollama,
                "qwen3:8b",
                "Qwen3 8B",
                Some(ModelTier::Economy),
                &[],
                &[],
            )?;
            db::reconcile_live(conn, &target_for_seed, &AgentType::Ollama, &[gemma])
        })
        .await
        .unwrap();

        let failure = preflight_check(&db, None, AgentType::Ollama, ModelTier::Economy, None, None)
            .await
            .expect("a seed Ollama does not list must not launch");
        assert_eq!(failure.model_id.as_deref(), Some("qwen3:8b"));
        assert_eq!(failure.reason, ModelUnavailableReason::Disappeared);
        assert_eq!(failure.recommended_action, "choose_replacement");

        // A bare seeded name is what Ollama lists as `:latest`: still served.
        let target_for_bare = db::agent_runtime_target_id(&AgentType::Ollama);
        let bare = db
            .with_conn(move |conn| {
                db::insert_migrated_seed(
                    conn,
                    &AgentType::Ollama,
                    "llama3.2",
                    "Llama 3.2",
                    Some(ModelTier::Reasoning),
                    &[],
                    &[],
                )?;
                db::reconcile_live(
                    conn,
                    &target_for_bare,
                    &AgentType::Ollama,
                    &[DiscoveredModel {
                        model_id: "llama3.2:latest".into(),
                        display_name: "llama3.2:latest".into(),
                        resolved_model: None,
                        description: None,
                        capabilities: vec!["chat".into()],
                        reasoning_modes: vec![],
                        default_reasoning_mode: None,
                    }],
                )?;
                Ok(db::list_for_target(conn, &target_for_bare)?
                    .into_iter()
                    .find(|entry| entry.model_id == "llama3.2")
                    .map(|entry| entry.availability))
            })
            .await
            .unwrap();
        assert_eq!(bare, Some(crate::models::ModelAvailability::Available));

        // Pulled later, the next listing makes it launchable again.
        db.with_conn(move |conn| db::reconcile_live(conn, &target, &AgentType::Ollama, &[qwen]))
            .await
            .unwrap();
        assert!(
            preflight_check(&db, None, AgentType::Ollama, ModelTier::Economy, None, None)
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn preflight_check_blocks_known_unavailable_model() {
        let db = test_db();
        db.with_conn(|conn| {
            db::insert_migrated_seed(
                conn,
                &AgentType::Codex,
                "gpt-5.6-luna",
                "GPT-5.6 Luna",
                Some(ModelTier::Economy),
                &[],
                &[],
            )?;
            db::mark_unavailable(
                conn,
                &db::agent_runtime_target_id(&AgentType::Codex),
                "gpt-5.6-luna",
                ModelUnavailableReason::Disappeared,
                Some("absent from the last live catalogue"),
            )?;
            db::reconcile_live(
                conn,
                &db::agent_runtime_target_id(&AgentType::Codex),
                &AgentType::Codex,
                &[DiscoveredModel {
                    model_id: "other-model".into(),
                    display_name: "Other model".into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec![],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                }],
            )?;
            db::mark_unavailable(
                conn,
                &db::agent_runtime_target_id(&AgentType::Codex),
                "gpt-5.6-luna",
                ModelUnavailableReason::Disappeared,
                Some("absent from the last live catalogue"),
            )?;
            Ok(())
        })
        .await
        .unwrap();

        let failure = preflight_check(&db, None, AgentType::Codex, ModelTier::Economy, None, None)
            .await
            .expect("known-unavailable model must fail preflight");
        assert_eq!(failure.model_id.as_deref(), Some("gpt-5.6-luna"));
        assert_eq!(failure.reason, ModelUnavailableReason::Disappeared);
        assert_eq!(failure.recommended_action, "choose_replacement");
    }

    #[tokio::test]
    async fn a_listed_model_the_proxy_refuses_is_refused_not_swapped_for_another() {
        // KT-941 — `vertex_ai/claude-sonnet-5` is listed but answers 404 (or is
        // denied by the proxy's tags). A healthy model sits right next to it, and
        // the launch must still stop and name the refused one: choosing for the
        // operator is a silent substitution.
        for reason in [
            ModelUnavailableReason::NotFound,
            ModelUnavailableReason::AccessDenied,
        ] {
            let db = test_db();
            db.with_conn(move |conn| {
                let listed = |id: &str| DiscoveredModel {
                    model_id: id.into(),
                    display_name: id.into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec![],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                };
                db::reconcile_live(
                    conn,
                    "http:connection-a",
                    &AgentType::LiteLlm,
                    &[
                        listed("vertex_ai/claude-sonnet-5"),
                        listed("claude-sonnet-4-6"),
                    ],
                )?;
                db::mark_unavailable(
                    conn,
                    "http:connection-a",
                    "vertex_ai/claude-sonnet-5",
                    reason,
                    Some("Not found or access denied (HTTP 404)"),
                )?;
                Ok(())
            })
            .await
            .unwrap();

            let failure = preflight_check(
                &db,
                Some("http:connection-a"),
                AgentType::LiteLlm,
                ModelTier::Default,
                Some("vertex_ai/claude-sonnet-5"),
                None,
            )
            .await
            .expect("a model the proxy refuses must fail preflight");
            assert_eq!(
                failure.model_id.as_deref(),
                Some("vertex_ai/claude-sonnet-5")
            );
            assert_eq!(failure.reason, reason);
            assert_eq!(failure.recommended_action, "choose_another_model");
            assert!(failure.replacement.is_none(), "{failure:?}");

            // The healthy sibling still launches when it is the one asked for.
            assert!(preflight_check(
                &db,
                Some("http:connection-a"),
                AgentType::LiteLlm,
                ModelTier::Default,
                Some("claude-sonnet-4-6"),
                None,
            )
            .await
            .is_none());
        }
    }

    #[tokio::test]
    async fn disappeared_claude_alias_names_live_resolved_model_replacement() {
        let database = test_db();
        database
            .with_conn(|conn| {
                let target = db::agent_runtime_target_id(&AgentType::ClaudeCode);
                let alias = DiscoveredModel {
                    model_id: "opus[1m]".into(),
                    display_name: "Opus 1M".into(),
                    resolved_model: Some("claude-opus-5-5".into()),
                    description: Some("Legacy long-context alias".into()),
                    capabilities: vec!["chat".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                };
                let live = DiscoveredModel {
                    model_id: "opus".into(),
                    display_name: "Opus".into(),
                    resolved_model: Some("claude-opus-5-5".into()),
                    description: Some("Current Opus alias".into()),
                    capabilities: vec!["chat".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                };
                let default = DiscoveredModel {
                    model_id: "default".into(),
                    display_name: "Default".into(),
                    resolved_model: Some("claude-opus-5-5".into()),
                    description: Some("Recommended model".into()),
                    capabilities: vec!["chat".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                };
                db::reconcile_live(
                    conn,
                    &target,
                    &AgentType::ClaudeCode,
                    &[alias, default.clone(), live.clone()],
                )?;
                db::reconcile_live(conn, &target, &AgentType::ClaudeCode, &[default, live])
            })
            .await
            .unwrap();

        let resolution = preflight_resolve(
            &database,
            None,
            AgentType::ClaudeCode,
            ModelTier::Reasoning,
            Some("opus[1m]"),
            None,
        )
        .await
        .expect("the disappeared alias has a same-agent live replacement");
        assert_eq!(resolution.requested_model.as_deref(), Some("opus[1m]"));
        assert_eq!(resolution.effective_model.as_deref(), Some("opus"));
        let warning = resolution.warning.expect("the replacement is never silent");
        assert_eq!(warning.reason, ModelUnavailableReason::Disappeared);
        assert_eq!(warning.requested_model, "opus[1m]");
        assert_eq!(warning.effective_model, "opus");
        assert_eq!(
            warning.replacement_source,
            CatalogReplacementSource::ResolvedModel
        );
        assert_eq!(warning.equivalent_tier, ModelTier::Reasoning);
    }

    #[tokio::test]
    async fn disappeared_model_without_resolved_identity_uses_equivalent_tier_default() {
        let database = test_db();
        database
            .with_conn(|conn| {
                let target = db::agent_runtime_target_id(&AgentType::ClaudeCode);
                let missing = DiscoveredModel {
                    model_id: "retired-reasoner".into(),
                    display_name: "Retired reasoner".into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec!["chat".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                };
                let live = DiscoveredModel {
                    model_id: "opus".into(),
                    display_name: "Opus".into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec!["chat".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                };
                db::reconcile_live(
                    conn,
                    &target,
                    &AgentType::ClaudeCode,
                    &[missing, live.clone()],
                )?;
                db::reconcile_live(conn, &target, &AgentType::ClaudeCode, &[live])
            })
            .await
            .unwrap();
        let mut tiers = ModelTiersConfig::default();
        tiers.claude_code.reasoning = Some("opus".into());

        let resolution = preflight_resolve(
            &database,
            None,
            AgentType::ClaudeCode,
            ModelTier::Reasoning,
            Some("retired-reasoner"),
            Some(&tiers),
        )
        .await
        .expect("the live equivalent-tier default replaces the missing model");
        assert_eq!(resolution.effective_model.as_deref(), Some("opus"));
        let warning = resolution.warning.unwrap();
        assert_eq!(
            warning.replacement_source,
            CatalogReplacementSource::EquivalentTier
        );
        assert_eq!(warning.equivalent_tier, ModelTier::Reasoning);
    }

    #[tokio::test]
    async fn disappeared_model_without_tier_config_uses_live_agent_default() {
        let database = test_db();
        database
            .with_conn(|conn| {
                let target = db::agent_runtime_target_id(&AgentType::ClaudeCode);
                let missing = DiscoveredModel {
                    model_id: "retired-reasoner".into(),
                    display_name: "Retired reasoner".into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec!["chat".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                };
                let live_default = DiscoveredModel {
                    model_id: "opus".into(),
                    display_name: "Opus".into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec!["chat".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                };
                db::reconcile_live(
                    conn,
                    &target,
                    &AgentType::ClaudeCode,
                    &[missing, live_default.clone()],
                )?;
                db::reconcile_live(conn, &target, &AgentType::ClaudeCode, &[live_default])
            })
            .await
            .unwrap();

        let resolution = preflight_resolve(
            &database,
            None,
            AgentType::ClaudeCode,
            ModelTier::Reasoning,
            Some("retired-reasoner"),
            None,
        )
        .await
        .expect("the live built-in tier default replaces the missing model");
        assert_eq!(resolution.effective_model.as_deref(), Some("opus"));
        let warning = resolution.warning.unwrap();
        assert_eq!(
            warning.replacement_source,
            CatalogReplacementSource::EquivalentTier
        );
        assert_eq!(warning.equivalent_tier, ModelTier::Reasoning);
    }

    #[tokio::test]
    async fn disappeared_model_without_same_agent_tier_replacement_is_explicitly_refused() {
        let database = test_db();
        database
            .with_conn(|conn| {
                let target = db::agent_runtime_target_id(&AgentType::ClaudeCode);
                let missing = DiscoveredModel {
                    model_id: "retired-reasoner".into(),
                    display_name: "Retired reasoner".into(),
                    resolved_model: None,
                    description: None,
                    capabilities: vec!["chat".into()],
                    reasoning_modes: vec![],
                    default_reasoning_mode: None,
                };
                db::reconcile_live(conn, &target, &AgentType::ClaudeCode, &[missing])?;
                db::reconcile_live(conn, &target, &AgentType::ClaudeCode, &[])
            })
            .await
            .unwrap();

        let failure = preflight_resolve(
            &database,
            None,
            AgentType::ClaudeCode,
            ModelTier::Reasoning,
            Some("retired-reasoner"),
            None,
        )
        .await
        .expect_err("no other agent or unavailable model may be selected");
        assert_eq!(failure.reason, ModelUnavailableReason::Disappeared);
        assert!(failure.detail.contains("no available replacement"));
        assert!(failure.detail.contains("Reasoning"));
        assert!(failure.detail.contains("ClaudeCode"));
    }

    #[tokio::test]
    async fn available_model_passes_preflight_without_rewrite_or_warning() {
        let database = test_db();
        database
            .with_conn(|conn| {
                db::reconcile_live(
                    conn,
                    &db::agent_runtime_target_id(&AgentType::ClaudeCode),
                    &AgentType::ClaudeCode,
                    &[DiscoveredModel {
                        model_id: "opus".into(),
                        display_name: "Opus".into(),
                        resolved_model: Some("claude-opus-5-5".into()),
                        description: None,
                        capabilities: vec!["chat".into()],
                        reasoning_modes: vec![],
                        default_reasoning_mode: None,
                    }],
                )
            })
            .await
            .unwrap();

        let resolution = preflight_resolve(
            &database,
            None,
            AgentType::ClaudeCode,
            ModelTier::Reasoning,
            Some("opus"),
            None,
        )
        .await
        .unwrap();
        assert_eq!(resolution.requested_model, resolution.effective_model);
        assert!(resolution.warning.is_none());
    }

    #[tokio::test]
    async fn refresh_alert_names_workflow_tier_and_quick_prompt_references() {
        let database = test_db();
        let target = db::agent_runtime_target_id(&AgentType::ClaudeCode);
        let alias = DiscoveredModel {
            model_id: "opus[1m]".into(),
            display_name: "Opus 1M".into(),
            resolved_model: Some("claude-opus-5-5".into()),
            description: None,
            capabilities: vec!["chat".into()],
            reasoning_modes: vec![],
            default_reasoning_mode: None,
        };
        let live = DiscoveredModel {
            model_id: "opus".into(),
            display_name: "Opus".into(),
            resolved_model: Some("claude-opus-5-5".into()),
            description: None,
            capabilities: vec!["chat".into()],
            reasoning_modes: vec![],
            default_reasoning_mode: None,
        };
        database
            .with_conn({
                let target = target.clone();
                let alias = alias.clone();
                let live = live.clone();
                move |conn| {
                    db::reconcile_live(
                        conn,
                        &target,
                        &AgentType::ClaudeCode,
                        &[alias, live],
                    )?;
                    let now = Utc::now().to_rfc3339();
                    conn.execute(
                        "INSERT INTO workflows \
                         (id, name, trigger_json, steps_json, created_at, updated_at) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
                        rusqlite::params![
                            "workflow-release",
                            "Release workflow",
                            r#"{"type":"Manual"}"#,
                            r#"[{"name":"orchestrator","step_type":{"type":"Agent"},"agent":"ClaudeCode","prompt_template":"Ship","agent_settings":{"model":"opus[1m]"}}]"#,
                            now,
                        ],
                    )?;
                    conn.execute(
                        "INSERT INTO quick_prompts \
                         (id, name, prompt_template, agent, tier, agent_settings_json, created_at, updated_at) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
                        rusqlite::params![
                            "qp-framing",
                            "Framing analysis",
                            "Analyse",
                            "ClaudeCode",
                            "reasoning",
                            r#"{"model":"opus[1m]"}"#,
                            now,
                        ],
                    )?;
                    Ok(())
                }
            })
            .await
            .unwrap();
        let mut config = crate::core::config::default_config();
        config.agents.model_tiers.claude_code.reasoning = Some("opus[1m]".into());

        let mut view = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Live(vec![live]),
                refresh_if_stale(&database, AgentType::ClaudeCode, true),
            )
            .await
            .unwrap();
        populate_reference_alerts(&database, &config, &mut view)
            .await
            .unwrap();

        assert_eq!(view.alerts.len(), 1);
        let alert = &view.alerts[0];
        assert_eq!(alert.model_id, "opus[1m]");
        assert_eq!(alert.replacement.as_deref(), Some("opus"));
        assert_eq!(
            alert
                .references
                .iter()
                .map(|reference| reference.label.as_str())
                .collect::<Vec<_>>(),
            [
                "ClaudeCode · Reasoning",
                "Framing analysis",
                "Release workflow · orchestrator",
            ]
        );
    }

    #[tokio::test]
    async fn preflight_surfaces_recent_refresh_failure_even_with_cached_model() {
        let db = test_db();
        db.with_conn(|conn| {
            let target = db::agent_runtime_target_id(&AgentType::Codex);
            db::insert_migrated_seed(
                conn,
                &AgentType::Codex,
                "gpt-5.6-luna",
                "GPT-5.6 Luna",
                Some(ModelTier::Economy),
                &[],
                &[],
            )?;
            db::record_refresh_failure(
                conn,
                &target,
                &AgentType::Codex,
                ModelUnavailableReason::AuthRequired,
                "login required",
            )
        })
        .await
        .unwrap();

        let failure = preflight_check(&db, None, AgentType::Codex, ModelTier::Economy, None, None)
            .await
            .expect("a recent failed bounded refresh must block launch");
        assert_eq!(failure.reason, ModelUnavailableReason::AuthRequired);
        assert_eq!(failure.recommended_action, "authenticate");
        assert_eq!(failure.detail, "login required");
    }

    #[tokio::test]
    async fn claude_transient_discovery_failure_keeps_a_known_available_model_launchable() {
        for reason in [
            ModelUnavailableReason::Timeout,
            ModelUnavailableReason::ProviderError,
        ] {
            let database = test_db();
            database
                .with_conn(move |conn| {
                    let target = db::agent_runtime_target_id(&AgentType::ClaudeCode);
                    db::insert_migrated_seed(
                        conn,
                        &AgentType::ClaudeCode,
                        &fable().model_id,
                        "Fable",
                        Some(ModelTier::Reasoning),
                        &["chat".into()],
                        &[],
                    )?;
                    db::reconcile_live(conn, &target, &AgentType::ClaudeCode, &[fable()])?;
                    db::record_refresh_failure(
                        conn,
                        &target,
                        &AgentType::ClaudeCode,
                        reason,
                        "temporary discovery failure",
                    )
                })
                .await
                .unwrap();
            for selected in [None, Some(fable().model_id)] {
                let failure = preflight_check(
                    &database,
                    None,
                    AgentType::ClaudeCode,
                    ModelTier::Reasoning,
                    selected.as_deref(),
                    None,
                )
                .await;
                assert!(
                    failure.is_none(),
                    "cached Available Claude model must survive {reason:?}: {failure:?}"
                );
            }
            let view = build_view(&database, "agent:claude-code".into(), AgentType::ClaudeCode)
                .await
                .unwrap();
            assert!(
                !view.live_refresh_ok,
                "launchability must not relabel a failed discovery as verified"
            );
            assert_eq!(view.last_error_reason, Some(reason));
            assert_eq!(view.models[0].provenance, ModelProvenance::Cached);
        }
    }

    #[tokio::test]
    async fn cached_claude_model_still_refuses_auth_missing_cli_and_unavailable_models() {
        for reason in [
            ModelUnavailableReason::AuthRequired,
            ModelUnavailableReason::CliMissing,
            ModelUnavailableReason::Timeout,
            ModelUnavailableReason::ProviderError,
        ] {
            let database = test_db();
            database
                .with_conn(move |conn| {
                    let target = db::agent_runtime_target_id(&AgentType::ClaudeCode);
                    db::reconcile_live(conn, &target, &AgentType::ClaudeCode, &[fable()])?;
                    if matches!(
                        reason,
                        ModelUnavailableReason::Timeout | ModelUnavailableReason::ProviderError
                    ) {
                        db::mark_unavailable(
                            conn,
                            &target,
                            &fable().model_id,
                            ModelUnavailableReason::Disappeared,
                            Some("removed from catalogue"),
                        )?;
                    }
                    db::record_refresh_failure(
                        conn,
                        &target,
                        &AgentType::ClaudeCode,
                        reason,
                        "discovery failed",
                    )
                })
                .await
                .unwrap();
            let failure = preflight_check(
                &database,
                None,
                AgentType::ClaudeCode,
                ModelTier::Default,
                Some(&fable().model_id),
                None,
            )
            .await
            .expect("real refusal must remain blocking");
            assert_eq!(failure.reason, reason);
            assert_eq!(failure.model_id.as_deref(), Some(fable().model_id.as_str()));
        }
    }

    #[tokio::test]
    async fn transient_catalog_failure_does_not_allow_unknown_claude_or_change_codex_policy() {
        for agent in [AgentType::ClaudeCode, AgentType::Codex] {
            for reason in [
                ModelUnavailableReason::Timeout,
                ModelUnavailableReason::ProviderError,
            ] {
                let database = test_db();
                let source_agent = agent.clone();
                database
                    .with_conn(move |conn| {
                        let target = db::agent_runtime_target_id(&source_agent);
                        if source_agent == AgentType::Codex {
                            db::reconcile_live(conn, &target, &source_agent, &[fable()])?;
                        }
                        db::record_refresh_failure(
                            conn,
                            &target,
                            &source_agent,
                            reason,
                            "discovery failed",
                        )
                    })
                    .await
                    .unwrap();
                let failure = preflight_check(
                    &database,
                    None,
                    agent.clone(),
                    ModelTier::Default,
                    Some(&fable().model_id),
                    None,
                )
                .await
                .expect("exception is only for known Available Claude entries");
                assert_eq!(failure.reason, reason);
            }
        }
    }

    #[tokio::test]
    async fn build_view_reports_stale_when_never_refreshed() {
        let db = test_db();
        let view = build_view(
            &db,
            db::agent_runtime_target_id(&AgentType::Codex),
            AgentType::Codex,
        )
        .await
        .unwrap();
        assert!(view.stale);
        assert!(!view.live_refresh_ok);
        assert!(view.models.is_empty());
    }

    fn offered(model_id: &str) -> DiscoveredModel {
        DiscoveredModel {
            model_id: model_id.into(),
            display_name: model_id.into(),
            resolved_model: None,
            description: None,
            capabilities: Vec::new(),
            reasoning_modes: Vec::new(),
            default_reasoning_mode: None,
        }
    }

    fn ids(models: &[DiscoveredModel]) -> Vec<&str> {
        models.iter().map(|model| model.model_id.as_str()).collect()
    }

    fn project_at(id: &str, name: &str, path: &std::path::Path) -> crate::models::Project {
        let now = Utc::now();
        crate::models::Project {
            pinned: false,
            id: id.into(),
            name: name.into(),
            path: path.to_string_lossy().into_owned(),
            repo_url: None,
            token_override: None,
            ai_config: crate::models::AiConfigStatus {
                detected: false,
                configs: vec![],
            },
            audit_status: crate::models::AiAuditStatus::NoTemplate,
            ai_todo_count: 0,
            tech_debt_count: 0,
            needs_docs_migration: false,
            path_exists: true,
            write_access: None,
            mcp_sync_report: None,
            default_skill_ids: vec![],
            default_profile_id: None,
            briefing_notes: None,
            linked_repos: vec![],
            workspace: None,
            created_at: now,
            updated_at: now,
        }
    }

    #[test]
    fn only_projects_with_their_own_opencode_config_are_asked() {
        let root = tempfile::TempDir::new().unwrap();
        let bench = root.path().join("bench");
        std::fs::create_dir_all(&bench).unwrap();
        std::fs::write(bench.join("opencode.json"), "{}").unwrap();
        let app = root.path().join("app");
        std::fs::create_dir_all(app.join(".opencode")).unwrap();
        std::fs::write(app.join(".opencode/opencode.jsonc"), "{}").unwrap();
        let plain = root.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();
        // A directory that is only named like a config is not a config.
        let impostor = root.path().join("impostor");
        std::fs::create_dir_all(impostor.join("opencode.json")).unwrap();
        let gone = root.path().join("gone");

        let (scopes, complete) = opencode_project_scopes(&[
            ("bench".into(), bench.clone()),
            ("app".into(), app.clone()),
            ("plain".into(), plain),
            ("impostor".into(), impostor),
            ("gone".into(), gone),
        ]);

        assert!(complete);
        assert_eq!(
            scopes,
            vec![("bench".to_string(), bench), ("app".to_string(), app)]
        );
    }

    /// A model only a project offers joins the list once, says where it is
    /// offered, and everything that reaches the list came from a session
    /// response: nothing is added, and what the user-level config offers is
    /// left exactly as discovered.
    #[test]
    fn a_project_only_model_joins_the_global_list_once_and_nothing_is_invented() {
        let global = DiscoveryOutcome::Live(vec![
            offered("opencode/big-pickle"),
            offered("anthropic/claude-sonnet"),
        ]);
        let merged = merge_project_scopes(
            global,
            vec![
                (
                    "bench".into(),
                    DiscoveryOutcome::Live(vec![
                        offered("opencode/big-pickle"),
                        offered("ollama/qwen3.8:27b"),
                    ]),
                ),
                (
                    "other".into(),
                    DiscoveryOutcome::Live(vec![offered("ollama/qwen3.8:27b")]),
                ),
            ],
            true,
        );

        let DiscoveryOutcome::Live(models) = merged else {
            panic!("a live global discovery stays live");
        };
        assert_eq!(
            ids(&models),
            vec![
                "opencode/big-pickle",
                "anthropic/claude-sonnet",
                "ollama/qwen3.8:27b"
            ]
        );
        assert_eq!(models[0].description, None);
        assert_eq!(models[1].description, None);
        let note = models[2].description.as_deref().expect("scope note");
        assert!(
            note.contains("bench") && !note.contains("other"),
            "the first project that offers it is named: {note}"
        );
    }

    #[test]
    fn a_failed_project_scope_leaves_the_rest_of_the_refresh_intact() {
        let merged = merge_project_scopes(
            DiscoveryOutcome::Live(vec![offered("opencode/big-pickle")]),
            vec![
                ("broken".into(), DiscoveryOutcome::Timeout),
                (
                    "denied".into(),
                    DiscoveryOutcome::AuthRequired("login".into()),
                ),
                ("nothing".into(), DiscoveryOutcome::Unsupported),
                (
                    "bench".into(),
                    DiscoveryOutcome::Live(vec![offered("ollama/qwen3.8:27b")]),
                ),
            ],
            true,
        );

        let DiscoveryOutcome::Listing {
            models,
            served: ServedListing::Partial,
        } = merged
        else {
            panic!("one project's failure must not fail the refresh");
        };
        assert_eq!(
            ids(&models),
            vec!["opencode/big-pickle", "ollama/qwen3.8:27b"]
        );
    }

    #[tokio::test]
    async fn an_incomplete_opencode_refresh_cannot_make_a_local_model_disappear() {
        let database = test_db();
        let local = "ollama/local";
        let snapshot = DiscoveryOutcome::Live(vec![offered(local)]);
        let refresh = || refresh_if_stale(&database, AgentType::OpenCode, true);
        TEST_DISCOVERY.scope(snapshot, refresh()).await.unwrap();
        for complete in [false, true] {
            let listing = merge_project_scopes(
                DiscoveryOutcome::Live(vec![offered("opencode/remote")]),
                vec![],
                complete,
            );
            let view = TEST_DISCOVERY.scope(listing, refresh()).await.unwrap();
            let entry = view.models.iter().find(|m| m.model_id == local).unwrap();
            assert_eq!(
                entry.unavailable_reason,
                complete.then_some(ModelUnavailableReason::Disappeared)
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn opencode_discovery_allows_a_cold_session_but_still_times_out() {
        let slow = |seconds| async move {
            tokio::time::sleep(Duration::from_secs(seconds)).await;
            DiscoveryOutcome::Live(vec![offered("ollama/local")])
        };
        assert!(matches!(
            bounded_discovery(&AgentType::OpenCode, slow(28)).await,
            DiscoveryOutcome::Live(_)
        ));
        assert_eq!(
            bounded_discovery(&AgentType::OpenCode, slow(100)).await,
            DiscoveryOutcome::Timeout
        );
        assert_eq!(
            bounded_discovery(&AgentType::Codex, slow(28)).await,
            DiscoveryOutcome::Timeout
        );
    }

    #[test]
    fn a_failed_user_level_discovery_is_never_masked_by_project_results() {
        for failure in [
            DiscoveryOutcome::Timeout,
            DiscoveryOutcome::CliMissing("opencode".into()),
            DiscoveryOutcome::Unsupported,
        ] {
            let merged = merge_project_scopes(
                failure.clone(),
                vec![(
                    "bench".into(),
                    DiscoveryOutcome::Live(vec![offered("ollama/qwen3.8:27b")]),
                )],
                true,
            );
            assert_eq!(merged, failure);
        }
    }

    /// OpenCode is wired to a local Ollama through a project's own config: the
    /// catalogue must list that model with the rest, and only what OpenCode
    /// reported. Drives the whole path — project list, scope choice, merge,
    /// persistence, the view Settings reads.
    #[tokio::test]
    async fn every_model_opencode_offers_reaches_the_catalogue_local_providers_included() {
        let root = tempfile::TempDir::new().unwrap();
        let bench = root.path().join("bench");
        std::fs::create_dir_all(&bench).unwrap();
        std::fs::write(bench.join("opencode.json"), "{}").unwrap();
        let plain = root.path().join("plain");
        std::fs::create_dir_all(&plain).unwrap();

        let database = test_db();
        let (bench_project, plain_project) = (
            project_at("p-bench", "bench", &bench),
            project_at("p-plain", "plain", &plain),
        );
        database
            .with_conn(move |conn| {
                crate::db::projects::insert_project(conn, &bench_project)?;
                crate::db::projects::insert_project(conn, &plain_project)?;
                // KT-2451 — OpenCode runs in a project only at Accès complet.
                crate::db::trust::set_level_for_tests(
                    conn,
                    crate::models::TrustScope::Instance,
                    None,
                    crate::models::TrustLevel::Full,
                    "t",
                )?;
                Ok(())
            })
            .await
            .unwrap();

        // What each directory's OpenCode session lists. Only `bench` has a config
        // of its own, so only `bench` may be asked.
        let asked = std::sync::Mutex::new(Vec::new());
        let bench_dir = bench.clone();
        let outcome = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Live(vec![
                    offered("opencode/big-pickle"),
                    offered("anthropic/claude-sonnet"),
                ]),
                discover_opencode_with(&database, |dir| {
                    asked.lock().unwrap().push(dir.clone());
                    let answer = if dir == bench_dir {
                        DiscoveryOutcome::Live(vec![
                            offered("opencode/big-pickle"),
                            offered("anthropic/claude-sonnet"),
                            offered("ollama/llama3.3:70b"),
                            offered("ollama/qwen3.8:27b"),
                        ])
                    } else {
                        DiscoveryOutcome::Unsupported
                    };
                    async move { answer }
                }),
            )
            .await;
        assert_eq!(*asked.lock().unwrap(), vec![bench]);

        let DiscoveryOutcome::Live(models) = outcome else {
            panic!("a live discovery stays live");
        };
        let target = db::agent_runtime_target_id(&AgentType::OpenCode);
        let reconcile_target = target.clone();
        database
            .with_conn(move |conn| {
                db::reconcile_live(conn, &reconcile_target, &AgentType::OpenCode, &models)
            })
            .await
            .unwrap();

        let view = build_view(&database, target, AgentType::OpenCode)
            .await
            .unwrap();
        let mut listed: Vec<&str> = view.models.iter().map(|m| m.model_id.as_str()).collect();
        listed.sort_unstable();
        assert_eq!(
            listed,
            vec![
                "anthropic/claude-sonnet",
                "ollama/llama3.3:70b",
                "ollama/qwen3.8:27b",
                "opencode/big-pickle",
            ],
            "every model OpenCode reported, and none it did not"
        );
        assert!(view
            .models
            .iter()
            .all(|model| model.availability == ModelAvailability::Available
                && model.provenance == ModelProvenance::Live));
    }

    /// KT-2451 (Claude 7) — below Accès complet OpenCode is never started in a
    /// project's directory to list models (it loads the project's plugins at
    /// once): only the neutral discovery runs, and the snapshot says it is partial.
    #[tokio::test]
    async fn opencode_discovery_below_full_access_never_starts_in_a_project() {
        let root = tempfile::TempDir::new().unwrap();
        let bench = root.path().join("bench");
        std::fs::create_dir_all(&bench).unwrap();
        std::fs::write(bench.join("opencode.json"), "{}").unwrap();
        let database = test_db();
        let bench_project = project_at("p-bench", "bench", &bench);
        database
            .with_conn(move |conn| crate::db::projects::insert_project(conn, &bench_project))
            .await
            .unwrap();
        let asked = std::sync::Mutex::new(Vec::new());
        let outcome = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Live(vec![offered("opencode/big-pickle")]),
                discover_opencode_with(&database, |dir| {
                    asked.lock().unwrap().push(dir.clone());
                    async move { DiscoveryOutcome::Live(vec![offered("ollama/qwen3.8:27b")]) }
                }),
            )
            .await;
        assert!(
            asked.lock().unwrap().is_empty(),
            "{:?}",
            asked.lock().unwrap()
        );
        let DiscoveryOutcome::Listing { models, served } = outcome else {
            panic!("a snapshot without the project scopes is partial: {outcome:?}");
        };
        assert_eq!(served, ServedListing::Partial);
        let ids: Vec<&str> = models.iter().map(|m| m.model_id.as_str()).collect();
        assert_eq!(ids, vec!["opencode/big-pickle"]);
    }

    fn listed(model_id: &str) -> DiscoveredModel {
        DiscoveredModel {
            model_id: model_id.into(),
            display_name: model_id.into(),
            resolved_model: None,
            description: None,
            capabilities: vec!["chat".into()],
            reasoning_modes: vec![],
            default_reasoning_mode: None,
        }
    }

    fn claude_reasoning(model: &str) -> ModelTiersConfig {
        ModelTiersConfig {
            claude_code: ModelTierConfig {
                reasoning: Some(model.into()),
                ..ModelTierConfig::default()
            },
            ..ModelTiersConfig::default()
        }
    }

    /// The three readers of the decision, on the same durable rows.
    async fn three_verdicts(
        db: &Database,
        agent: AgentType,
        tier: ModelTier,
        tiers: &ModelTiersConfig,
        live: Vec<DiscoveredModel>,
    ) -> (
        Result<CatalogPreflightResolution, Box<CatalogPreflightFailure>>,
        Result<CatalogPreflightResolution, Box<CatalogPreflightFailure>>,
        CatalogTierVerdict,
    ) {
        let listed_now = launch_verdict(db, None, agent.clone(), tier, None, Some(tiers)).await;
        let launched = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Live(live),
                preflight_resolve(db, None, agent.clone(), tier, None, Some(tiers)),
            )
            .await;
        let mut view = build_view(db, db::agent_runtime_target_id(&agent), agent)
            .await
            .unwrap();
        populate_tier_verdicts(&mut view, tiers, AgentStart::Ready);
        let picker = view
            .tier_verdicts
            .into_iter()
            .find(|verdict| verdict.tier == tier)
            .unwrap();
        (listed_now, launched, picker)
    }

    /// KT-860 — the real 0.14 inputs: tier `reasoning` pinned to `opus[1m]`,
    /// which the CLI stopped listing. Every reader reaches the preflight's own
    /// verdict, and none of them reports the pinned alias as what runs.
    #[tokio::test]
    async fn kt860_every_reader_shares_the_preflight_verdict_on_a_disappeared_alias() {
        let db = test_db();
        let target = db::agent_runtime_target_id(&AgentType::ClaudeCode);
        db.with_conn(move |conn| {
            db::insert_migrated_seed(
                conn,
                &AgentType::ClaudeCode,
                "opus",
                "opus",
                Some(ModelTier::Reasoning),
                &["chat".into()],
                &[],
            )?;
            db::reconcile_live(
                conn,
                &target,
                &AgentType::ClaudeCode,
                &[listed("opus[1m]"), listed("opus"), listed("sonnet")],
            )?;
            db::reconcile_live(
                conn,
                &target,
                &AgentType::ClaudeCode,
                &[listed("opus"), listed("sonnet")],
            )
        })
        .await
        .unwrap();
        let tiers = claude_reasoning("opus[1m]");
        let (listed_now, launched, picker) = three_verdicts(
            &db,
            AgentType::ClaudeCode,
            ModelTier::Reasoning,
            &tiers,
            vec![listed("opus"), listed("sonnet")],
        )
        .await;
        let launched = launched.expect("an equivalent tier replaces the alias");
        assert_eq!(listed_now.as_ref().ok(), Some(&launched));
        assert_eq!(launched.effective_model.as_deref(), Some("opus"));
        assert!(picker.launchable);
        assert_eq!(picker.requested_model.as_deref(), Some("opus[1m]"));
        assert_eq!(picker.effective_model.as_deref(), Some("opus"));
        assert_eq!(picker.reason, Some(ModelUnavailableReason::Disappeared));
    }

    /// KT-860 — with no replacement, the preflight refuses, so the listing and
    /// the pickers must refuse too, with the same reason and model.
    #[tokio::test]
    async fn kt860_a_tier_the_preflight_refuses_is_refused_by_every_reader() {
        let db = test_db();
        let target = db::agent_runtime_target_id(&AgentType::ClaudeCode);
        db.with_conn(move |conn| {
            db::reconcile_live(
                conn,
                &target,
                &AgentType::ClaudeCode,
                &[listed("claude-fable-5[1m]"), listed("sonnet")],
            )?;
            db::reconcile_live(conn, &target, &AgentType::ClaudeCode, &[listed("sonnet")])
        })
        .await
        .unwrap();
        let tiers = claude_reasoning("claude-fable-5[1m]");
        let (listed_now, launched, picker) = three_verdicts(
            &db,
            AgentType::ClaudeCode,
            ModelTier::Reasoning,
            &tiers,
            vec![listed("sonnet")],
        )
        .await;
        let launched = launched.expect_err("no replacement exists: the launch is refused");
        assert_eq!(listed_now.expect_err("the listing refuses too"), launched);
        assert_eq!(launched.model_id.as_deref(), Some("claude-fable-5[1m]"));
        assert_eq!(launched.reason, ModelUnavailableReason::Disappeared);
        assert!(!picker.launchable);
        assert_eq!(
            picker.requested_model.as_deref(),
            Some("claude-fable-5[1m]")
        );
        assert_eq!(picker.reason, Some(launched.reason));
        assert_eq!(picker.detail.as_deref(), Some(launched.detail.as_str()));

        let diagnostic = preflight_refusal_diagnostic(&launched);
        let head: String = diagnostic.chars().take(160).collect();
        assert!(head.contains("`claude-fable-5[1m]`"), "{diagnostic}");
        assert!(head.contains("disappeared"), "{diagnostic}");
    }

    async fn seed_codex_reasoning_pin(db: &Database) {
        db.with_conn(|conn| {
            db::insert_migrated_seed(
                conn,
                &AgentType::Codex,
                "gpt-5.6-sol",
                "gpt-5.6-sol",
                Some(ModelTier::Reasoning),
                &["chat".into()],
                &[],
            )
        })
        .await
        .unwrap();
    }

    async fn reconcile_codex(db: &Database, models: Vec<DiscoveredModel>, served: ServedListing) {
        TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Listing { models, served },
                refresh_if_stale(db, AgentType::Codex, true),
            )
            .await
            .unwrap();
    }

    fn codex_entry(view: &ModelCatalogView, model: &str) -> CatalogModelEntry {
        view.models
            .iter()
            .find(|entry| entry.model_id == model)
            .cloned()
            .unwrap()
    }

    /// KT-667 — a pin absent from a COMPLETE Codex listing is announced before
    /// launch, and still launches: a listing is not proof of access.
    #[tokio::test]
    async fn kt667_a_pin_missing_from_a_complete_listing_warns_and_still_launches() {
        let db = test_db();
        seed_codex_reasoning_pin(&db).await;
        reconcile_codex(
            &db,
            vec![listed("gpt-6-astra")],
            ServedListing::Complete(vec!["gpt-6-astra".into()]),
        )
        .await;
        let tiers = ModelTiersConfig::default();
        let (listed_now, launched, picker) =
            three_verdicts(&db, AgentType::Codex, ModelTier::Reasoning, &tiers, vec![]).await;
        let launched = launched.expect("not listed is a warning, never a refusal");
        assert_eq!(listed_now.as_ref().ok(), Some(&launched));
        assert_eq!(launched.effective_model.as_deref(), Some("gpt-5.6-sol"));
        assert!(launched.warning.is_none(), "no replacement: {launched:?}");
        let notice = launched.notice.expect("announced before launch");
        assert!(notice.contains("`gpt-5.6-sol`"), "{notice}");
        assert!(notice.contains("complete model list"), "{notice}");
        assert!(picker.launchable);
        assert_eq!(picker.notice.as_deref(), Some(notice.as_str()));
    }

    /// KT-667 — the same evidence gives the same verdict whatever the history:
    /// a model once listed, then absent from a complete listing, then seen by a
    /// partial and a failed listing, stays requested and is never refused.
    #[tokio::test]
    async fn kt667_a_listed_model_that_leaves_the_listing_warns_and_is_never_refused() {
        let db = test_db();
        let tiers = ModelTiersConfig {
            codex: ModelTierConfig {
                reasoning: Some("gpt-5.6-sol".into()),
                ..ModelTierConfig::default()
            },
            ..ModelTiersConfig::default()
        };
        reconcile_codex(
            &db,
            vec![listed("gpt-5.6-sol"), listed("gpt-6-astra")],
            ServedListing::Complete(vec!["gpt-5.6-sol".into(), "gpt-6-astra".into()]),
        )
        .await;
        let first = launch_verdict(
            &db,
            None,
            AgentType::Codex,
            ModelTier::Reasoning,
            None,
            Some(&tiers),
        )
        .await
        .unwrap();
        assert!(
            first.notice.is_none() && first.warning.is_none(),
            "{first:?}"
        );

        reconcile_codex(
            &db,
            vec![listed("gpt-6-astra")],
            ServedListing::Complete(vec!["gpt-6-astra".into()]),
        )
        .await;
        let absent = launch_verdict(
            &db,
            None,
            AgentType::Codex,
            ModelTier::Reasoning,
            None,
            Some(&tiers),
        )
        .await
        .expect("never refused");
        assert_eq!(absent.effective_model.as_deref(), Some("gpt-5.6-sol"));
        assert!(absent.warning.is_none(), "no replacement: {absent:?}");
        assert!(absent.notice.is_some(), "{absent:?}");
        let launched = TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::Listing {
                    models: vec![listed("gpt-6-astra")],
                    served: ServedListing::Complete(vec!["gpt-6-astra".into()]),
                },
                preflight_resolve(
                    &db,
                    None,
                    AgentType::Codex,
                    ModelTier::Reasoning,
                    None,
                    Some(&tiers),
                ),
            )
            .await
            .expect("the launch tries the requested model");
        assert_eq!(launched, absent);

        reconcile_codex(&db, vec![listed("gpt-6-astra")], ServedListing::Partial).await;
        let unknown = launch_verdict(
            &db,
            None,
            AgentType::Codex,
            ModelTier::Reasoning,
            None,
            Some(&tiers),
        )
        .await
        .expect("never refused");
        assert_eq!(unknown.effective_model.as_deref(), Some("gpt-5.6-sol"));
        assert!(
            unknown.notice.is_none() && unknown.warning.is_none(),
            "{unknown:?}"
        );
        let view = build_view(&db, "agent:codex".into(), AgentType::Codex)
            .await
            .unwrap();
        let entry = codex_entry(&view, "gpt-5.6-sol");
        assert_eq!(entry.availability, ModelAvailability::Available);
        assert_eq!(entry.listing, CatalogListing::Unknown);
    }

    /// KT-667 — a refusal the provider actually returned is the one path that
    /// refuses a Codex model, with its own reason.
    #[tokio::test]
    async fn kt667_a_recorded_provider_refusal_refuses_the_model() {
        let db = test_db();
        reconcile_codex(
            &db,
            vec![listed("gpt-5.6-sol")],
            ServedListing::Complete(vec!["gpt-5.6-sol".into()]),
        )
        .await;
        db.with_conn(|conn| {
            db::mark_unavailable(
                conn,
                &db::agent_runtime_target_id(&AgentType::Codex),
                "gpt-5.6-sol",
                ModelUnavailableReason::NotFound,
                Some("provider answered 404 for this model"),
            )
        })
        .await
        .unwrap();
        let failure = launch_verdict(
            &db,
            None,
            AgentType::Codex,
            ModelTier::Reasoning,
            Some("gpt-5.6-sol"),
            None,
        )
        .await
        .expect_err("a provider refusal refuses");
        assert_eq!(failure.reason, ModelUnavailableReason::NotFound);
        assert_eq!(failure.detail, "provider answered 404 for this model");
        // A later complete listing that still shows it does not lift the refusal.
        reconcile_codex(
            &db,
            vec![listed("gpt-5.6-sol")],
            ServedListing::Complete(vec!["gpt-5.6-sol".into()]),
        )
        .await;
        assert!(launch_verdict(
            &db,
            None,
            AgentType::Codex,
            ModelTier::Reasoning,
            Some("gpt-5.6-sol"),
            None
        )
        .await
        .is_err());
    }

    /// KT-667 — a hidden model is listed: neither warned about nor refuted, and
    /// one a past visible-only listing refuted becomes available again.
    #[tokio::test]
    async fn kt667_a_hidden_model_counts_as_listed() {
        let db = test_db();
        seed_codex_reasoning_pin(&db).await;
        db.with_conn(|conn| {
            let target = db::agent_runtime_target_id(&AgentType::Codex);
            db::reconcile_live(conn, &target, &AgentType::Codex, &[listed("gpt-5.5")])?;
            db::reconcile_live(conn, &target, &AgentType::Codex, &[listed("gpt-6-astra")])
        })
        .await
        .unwrap();
        reconcile_codex(
            &db,
            vec![listed("gpt-6-astra")],
            ServedListing::Complete(vec![
                "gpt-6-astra".into(),
                "gpt-5.6-sol".into(),
                "gpt-5.5".into(),
            ]),
        )
        .await;
        let view = build_view(&db, "agent:codex".into(), AgentType::Codex)
            .await
            .unwrap();
        assert_eq!(
            codex_entry(&view, "gpt-5.6-sol").listing,
            CatalogListing::Listed
        );
        let restored = codex_entry(&view, "gpt-5.5");
        assert_eq!(restored.availability, ModelAvailability::Available);
        assert_eq!(restored.listing, CatalogListing::Listed);
        let verdict = launch_verdict(
            &db,
            None,
            AgentType::Codex,
            ModelTier::Reasoning,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(verdict.notice.is_none(), "{verdict:?}");
    }

    /// KT-667 — a partial listing (page cap) proves no absence: nothing is
    /// refuted and the evidence returns to unknown.
    #[tokio::test]
    async fn kt667_a_partial_listing_refutes_nothing() {
        let db = test_db();
        seed_codex_reasoning_pin(&db).await;
        reconcile_codex(
            &db,
            vec![listed("gpt-6-astra"), listed("gpt-6-luna")],
            ServedListing::Complete(vec!["gpt-6-astra".into(), "gpt-6-luna".into()]),
        )
        .await;
        reconcile_codex(&db, vec![listed("gpt-6-astra")], ServedListing::Partial).await;
        let unknown = |view: &ModelCatalogView| {
            let luna = codex_entry(view, "gpt-6-luna");
            assert_eq!(luna.availability, ModelAvailability::Available);
            assert_eq!(luna.listing, CatalogListing::Unknown);
            assert_eq!(
                codex_entry(view, "gpt-5.6-sol").listing,
                CatalogListing::Unknown
            );
        };
        let view = build_view(&db, "agent:codex".into(), AgentType::Codex)
            .await
            .unwrap();
        unknown(&view);
        let verdict = launch_verdict(
            &db,
            None,
            AgentType::Codex,
            ModelTier::Reasoning,
            None,
            None,
        )
        .await
        .unwrap();
        assert!(
            verdict.notice.is_none() && verdict.warning.is_none(),
            "{verdict:?}"
        );

        // A failed refresh keeps the existing Codex refresh-failure policy, and
        // still refutes no model nor records any absence.
        TEST_DISCOVERY
            .scope(
                DiscoveryOutcome::ProviderError("app-server crashed".into()),
                refresh_if_stale(&db, AgentType::Codex, true),
            )
            .await
            .unwrap();
        let view = build_view(&db, "agent:codex".into(), AgentType::Codex)
            .await
            .unwrap();
        unknown(&view);
    }

    /// KT-667 — the refusal keeps the provider's constraint, names the model
    /// and qualifies the versions, without claiming an update cannot help.
    #[test]
    fn kt667_codex_upgrade_advice_names_the_model_and_qualified_versions() {
        let raw = r#"{"type":"error","status":400,"error":{"type":"invalid_request_error","message":"The 'gpt-5.6-sol' model requires a newer version of Codex. Please upgrade to the latest app or CLI and try again."}}"#;
        for (installed, latest) in [
            (Some("0.160.1"), Some("0.160.1")),
            (Some("0.136.0"), Some("0.160.1")),
            (Some("0.154.0"), None),
            (None, None),
        ] {
            let message =
                codex_model_refusal_message_with(raw, installed, latest).expect("recognised");
            assert!(message.contains("`gpt-5.6-sol`"), "{message}");
            assert!(
                message.contains("requires a newer version of Codex"),
                "{message}"
            );
            assert!(!message.contains("will not help"), "{message}");
            assert!(!message.contains("Please upgrade"), "{message}");
            if let Some(installed) = installed {
                assert!(
                    message.contains(&format!("detected Codex CLI v{installed}")),
                    "{message}"
                );
            }
            if let Some(latest) = latest {
                assert!(
                    message.contains(&format!("latest known release is v{latest}")),
                    "{message}"
                );
            }
        }
        assert!(codex_model_refusal_message_with("rate limited", None, None).is_none());
    }

    fn runtime_view(
        agent: AgentType,
        reason: Option<ModelUnavailableReason>,
        code: Option<CatalogReasonCode>,
    ) -> ModelCatalogView {
        ModelCatalogView {
            runtime_target_id: db::agent_runtime_target_id(&agent),
            target_label: None,
            agent_type: agent,
            models: Vec::new(),
            live_refresh_ok: false,
            stale: true,
            last_live_success_at: None,
            last_attempt_at: Some(Utc::now()),
            last_error_reason: reason,
            last_error_detail: reason.map(|_| "as recorded".to_string()),
            last_error_code: code,
            alerts: Vec::new(),
            tier_verdicts: Vec::new(),
        }
    }

    /// KT-2323 — a tier with no model of its own runs the runtime's default: it
    /// cannot launch when the CLI is missing or the native agent is not enabled,
    /// and a refresh error about models leaves it launchable.
    #[test]
    fn a_tier_without_a_model_is_unlaunchable_when_its_runtime_cannot_start() {
        let tiers = ModelTiersConfig::default();
        let cases = [
            (
                runtime_view(
                    AgentType::Codex,
                    Some(ModelUnavailableReason::CliMissing),
                    None,
                ),
                Some(ModelUnavailableReason::CliMissing),
            ),
            (
                runtime_view(
                    AgentType::GeminiCli,
                    Some(ModelUnavailableReason::ProviderError),
                    Some(CatalogReasonCode::NativeFullAccessRequired {
                        agent: "Gemini CLI".into(),
                    }),
                ),
                Some(ModelUnavailableReason::ProviderError),
            ),
            (
                runtime_view(
                    AgentType::Codex,
                    Some(ModelUnavailableReason::Timeout),
                    None,
                ),
                None,
            ),
            (runtime_view(AgentType::Codex, None, None), None),
        ];
        for (mut view, refused) in cases {
            let label = format!("{:?} {:?}", view.agent_type, view.last_error_reason);
            populate_tier_verdicts(&mut view, &tiers, AgentStart::Ready);
            let defaults: Vec<_> = view
                .tier_verdicts
                .iter()
                .filter(|verdict| verdict.requested_model.is_none())
                .collect();
            assert!(!defaults.is_empty(), "{label}: a tier runs the default");
            for verdict in defaults {
                assert_eq!(
                    verdict.launchable,
                    refused.is_none(),
                    "{label}: {verdict:?}"
                );
                assert_eq!(verdict.reason, refused, "{label}: {verdict:?}");
                if refused.is_some() {
                    assert_eq!(verdict.detail.as_deref(), Some("as recorded"), "{label}");
                    assert_eq!(verdict.detail_code, view.last_error_code, "{label}");
                }
            }
        }
    }

    /// KT-2323 — an agent that cannot start by the launch's rules (CLI missing,
    /// turned off, native agent not enabled) refuses every tier, with a model or
    /// without, even when no refresh recorded why.
    #[test]
    fn an_agent_that_cannot_start_refuses_every_tier_with_its_reason_code() {
        let mut tiers = ModelTiersConfig::default();
        tiers.codex.economy = Some("gpt-5-mini".into());
        tiers.gemini_cli.economy = Some("gemini-2.5-flash".into());
        let cases = [
            (
                AgentType::Codex,
                AgentStart::NotInstalled,
                ModelUnavailableReason::CliMissing,
                CatalogReasonCode::AgentCliMissing {
                    agent: "Codex".into(),
                },
            ),
            (
                AgentType::Codex,
                AgentStart::TurnedOff,
                ModelUnavailableReason::ProviderError,
                CatalogReasonCode::AgentTurnedOff {
                    agent: "Codex".into(),
                },
            ),
            (
                AgentType::GeminiCli,
                AgentStart::NativeNotEnabled,
                ModelUnavailableReason::ProviderError,
                CatalogReasonCode::NativeFullAccessRequired {
                    agent: "Gemini CLI".into(),
                },
            ),
        ];
        for (agent, start, reason, code) in cases {
            let mut view = runtime_view(agent.clone(), None, None);
            populate_tier_verdicts(&mut view, &tiers, start);
            assert_eq!(view.tier_verdicts.len(), 3, "{agent:?}");
            assert!(
                view.tier_verdicts
                    .iter()
                    .any(|verdict| verdict.requested_model.is_some()),
                "{agent:?}: a tier names a model"
            );
            for verdict in &view.tier_verdicts {
                assert!(!verdict.launchable, "{agent:?} {start:?}: {verdict:?}");
                assert_eq!(verdict.reason, Some(reason), "{agent:?} {start:?}");
                assert_eq!(
                    verdict.detail_code.as_ref(),
                    Some(&code),
                    "{agent:?} {start:?}"
                );
            }
            let mut ready = runtime_view(agent.clone(), None, None);
            populate_tier_verdicts(&mut ready, &tiers, AgentStart::Ready);
            assert!(
                ready.tier_verdicts.iter().any(|verdict| verdict.launchable),
                "{agent:?}: a ready agent keeps its launchable tiers"
            );
        }
    }

    #[tokio::test]
    async fn opencode_replacement_stays_with_the_requested_provider() {
        let database = test_db();
        database
            .with_conn(|conn| {
                let target = db::agent_runtime_target_id(&AgentType::OpenCode);
                let mut missing = offered("ollama/local-old");
                let old = offered("ollama/no-alias");
                let mut remote = offered("gateway/remote");
                let local = offered("ollama/local-new");
                missing.resolved_model = Some("shared-name".into());
                remote.resolved_model = missing.resolved_model.clone();
                db::reconcile_live(
                    conn,
                    &target,
                    &AgentType::OpenCode,
                    &[missing, old, remote.clone(), local.clone()],
                )?;
                db::reconcile_live(conn, &target, &AgentType::OpenCode, &[remote, local])
            })
            .await
            .unwrap();
        let mut tiers = ModelTiersConfig::default();
        for requested in ["ollama/local-old", "ollama/no-alias"] {
            for configured in ["gateway/remote", "ollama/local-new"] {
                tiers.open_code.reasoning = Some(configured.into());
                let result = preflight_resolve(
                    &database,
                    None,
                    AgentType::OpenCode,
                    ModelTier::Reasoning,
                    Some(requested),
                    Some(&tiers),
                )
                .await;
                if configured == "gateway/remote" {
                    assert_eq!(
                        result
                            .expect_err("an alias or tier cannot switch providers")
                            .reason,
                        ModelUnavailableReason::Disappeared
                    );
                } else {
                    let resolution = result.expect("a configured local alternative still works");
                    assert_eq!(resolution.effective_model.as_deref(), Some(configured));
                }
            }
        }
    }
}
