// Starting the agent of one audit step (Full and partial share it).
//
// A CLI agent brings its own filesystem: the step hands it the prompt and the
// project path and it writes `docs/` itself. An HTTP agent (Ollama, LiteLLM) has
// none — every read and write it makes is a native tool Kronn executes for it
// (KT-338), and those tools only exist when the run is given an executor. The
// audit used to pass none, so admitting such an agent would have produced steps
// that "succeed" without writing anything (KT-924). Here the executor is scoped
// to the project directory the pipeline validates, and the settings an HTTP
// provider needs — tier models, endpoints, context ceilings, wall-clock — are
// read from the config the way a workflow or a discussion reads them.

use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::agents::runner::{self, AgentProcess, AgentStartConfig};
use crate::models::setup::HttpEndpoints;
use crate::models::{AgentType, ModelTier, ModelTiersConfig, TokensConfig};
use crate::AppState;

/// What an HTTP provider reads from Settings. Snapshotted once per audit, so every
/// step of a run resolves the same endpoints even if Settings change underneath it.
pub struct HttpSettings {
    endpoints: HttpEndpoints,
    ollama_context_overrides: HashMap<String, u64>,
    request_timeout: Duration,
}

impl HttpSettings {
    async fn load(state: &AppState, agent: &AgentType) -> Self {
        let cfg = state.config.read().await;
        let minutes = if *agent == AgentType::Ollama {
            cfg.server.local_agent_global_timeout_min
        } else {
            cfg.server.agent_global_timeout_min
        };
        Self {
            endpoints: HttpEndpoints::from_agents(&cfg.agents),
            ollama_context_overrides: cfg.server.ollama_context_overrides.clone(),
            request_timeout: Duration::from_secs(
                u64::from(crate::models::clamp_agent_global_timeout_min(u64::from(
                    minutes,
                ))) * 60,
            ),
        }
    }
}

/// The tokens of an audit run so far: its finished steps added up. Unknown — not
/// zero — until a step's agent has reported something, so a runtime that reports
/// nothing never makes a run look free (KT-927).
#[derive(Debug, Default, Clone, Copy)]
pub struct RunTokens {
    total: u64,
    known: bool,
    /// The highest running total shown so far: the live counter never goes down
    /// (KT-1313).
    shown: u64,
}

impl RunTokens {
    /// Count a finished step. A step of unknown cost leaves the tally as it was.
    pub fn add(&mut self, step: Option<u64>) {
        if let Some(step) = step {
            self.total = self.total.saturating_add(step);
            self.known = true;
        }
    }

    /// The run's total, `None` while no step has reported.
    pub fn total(&self) -> Option<u64> {
        self.known.then_some(self.total)
    }

    /// The running total with the step in progress at its latest reading,
    /// never below one already shown.
    pub fn with(&mut self, step: u64) -> u64 {
        self.shown = self.total.saturating_add(step).max(self.shown);
        self.shown
    }
}

/// The usage of one attempt of a Claude stream-json step. Each model call
/// (turn) reports its own usage; only the final `result` line states the
/// whole run's. A step stopped mid-way never reaches that line, so the turns
/// are summed as they come, and the final line replaces the sum when it
/// arrives. The reading never goes down (KT-1313).
#[derive(Debug, Default, Clone, Copy)]
pub struct StreamTurns {
    summed: Option<crate::db::audit_runs::StepTokens>,
}

impl StreamTurns {
    /// The attempt's usage once `reading` is folded into `current`.
    pub fn fold(
        &mut self,
        current: crate::db::audit_runs::StepTokens,
        reading: crate::db::audit_runs::StepTokens,
        is_final: bool,
    ) -> crate::db::audit_runs::StepTokens {
        let next = if is_final {
            reading
        } else {
            let sum = self.summed.map_or(reading, |sum| sum.across_turns(reading));
            self.summed = Some(sum);
            sum
        };
        match (current.total(), next.total()) {
            (Some(seen), Some(now)) if now < seen => current,
            _ => next,
        }
    }
}

pub struct AuditAgentLauncher {
    state: AppState,
    /// The models Settings give each tier, for every agent family. Snapshotted
    /// like [`HttpSettings`], and what `run_model` calls configured.
    model_tiers: ModelTiersConfig,
    /// `None` for a CLI agent: its spawn is left exactly as it always was.
    pub http: Option<HttpSettings>,
    /// The agent runs inside Kronn's ACP host: OpenCode and the other native ACP
    /// agents, and Claude and Codex through their adapters. What `start` hands
    /// back is then a lifeline process, not the agent (KT-927).
    acp: bool,
    /// Whether a CLI agent may run unconfined: never a native ACP agent (its
    /// broker reach follows the level), otherwise the level of the audit's
    /// origin, read again at each step.
    full_access: bool,
    /// KT-2451 — the launch behind the audit: the agent whose bridge token
    /// called the route. `None` for a human: the instance's level decides.
    opener: Option<crate::db::trust::TrustOrigin>,
    /// The named connection the user picked for an HTTP agent (KT-980), with
    /// its resolved endpoint and key. `None` uses the provider's default slot.
    connection: Option<(
        crate::models::ExternalApiConnection,
        crate::agents::runner::ExternalHttpRuntime,
    )>,
    /// The exact model the user picked, instead of the tier's (KT-2753).
    model: Option<String>,
    /// The models every step of the run reported serving (KT-997).
    provenance: crate::agents::provenance::AgentProvenanceCapture,
    /// The run this launcher serves, once its row exists (KT-1324): the
    /// agents it starts carry the run's tag so boot can stop them.
    run_id: std::sync::OnceLock<String>,
    /// The audited project, whose own personal-settings value its agents follow.
    project_id: std::sync::OnceLock<String>,
    /// KT-2734 — where the run documents the project. Never bound for a
    /// cross-audit call: its agents write nothing.
    docs_at: std::sync::OnceLock<(std::path::PathBuf, String)>,
    /// That folder, pinned before the first step a confined launch may write it.
    docs: std::sync::OnceLock<
        Result<crate::core::audit_docs::AuditDocs, crate::core::audit_docs::Refusal>,
    >,
}

impl AuditAgentLauncher {
    pub async fn new(state: &AppState, agent: &AgentType) -> Self {
        Self::with_route(state, agent, crate::acp::resolve_acp_route(agent)).await
    }

    /// `new` with the ACP route given rather than read from the environment, so a
    /// test can pick it without mutating process-wide variables.
    pub async fn with_route(
        state: &AppState,
        agent: &AgentType,
        route: crate::acp::AcpProductionRoute,
    ) -> Self {
        let http = if runner::is_http_chat_agent(agent) {
            Some(HttpSettings::load(state, agent).await)
        } else {
            None
        };
        let acp = matches!(
            route,
            crate::acp::AcpProductionRoute::NativeAcp | crate::acp::AcpProductionRoute::AdaptedAcp
        );
        // A native agent's switch is its enable: its reach is the broker's.
        let full_access = route != crate::acp::AcpProductionRoute::NativeAcp;
        let model_tiers = state.config.read().await.agents.model_tiers.clone();
        Self {
            state: state.clone(),
            model_tiers,
            http,
            acp,
            full_access,
            opener: None,
            connection: None,
            model: None,
            provenance: Default::default(),
            run_id: std::sync::OnceLock::new(),
            project_id: std::sync::OnceLock::new(),
            docs_at: std::sync::OnceLock::new(),
            docs: std::sync::OnceLock::new(),
        }
    }

    /// Tag every agent this launcher starts from now on with the run's id. Set
    /// once the run is recorded; a launcher never bound (a cross-audit call)
    /// starts untagged agents.
    pub fn bind_run(&self, run_id: &str) {
        let _ = self.run_id.set(run_id.to_string());
    }

    /// Bind the audited project: its agents then follow the project's own
    /// "read or ignore the personal settings" value, not only the global one.
    pub fn bind_project(&self, project_id: &str) {
        let _ = self.project_id.set(project_id.to_string());
    }

    /// Bind the folder the run documents the project in: below Full access, all a
    /// Claude Code or Codex step may write. Pinned now, and created if missing, only
    /// when the run is confined: another launch leaves the project as it found it.
    pub fn bind_docs(&self, project_path: &Path, docs_root: &crate::core::docs_location::DocsRoot) {
        let at = (project_path.to_path_buf(), docs_root.rel().to_string());
        let _ = self.docs_at.set(at);
        if self.http.is_none() && !self.full_access {
            self.pinned_docs();
        }
    }

    fn pinned_docs(
        &self,
    ) -> Option<&Result<crate::core::audit_docs::AuditDocs, crate::core::audit_docs::Refusal>> {
        let (project, rel) = self.docs_at.get()?;
        Some(
            self.docs
                .get_or_init(|| crate::core::audit_docs::AuditDocs::pin(project, rel)),
        )
    }

    /// Launcher for one audit request, held to `opener`'s level (`None`: a
    /// human, the instance's). A named connection must exist and target this
    /// agent; an HTTP agent's `Custom` target requires one.
    pub async fn for_request(
        state: &AppState,
        agent: &AgentType,
        connection_id: Option<&str>,
        opener: Option<&crate::db::trust::TrustOrigin>,
    ) -> Result<Self, String> {
        let mut launcher = Self::new(state, agent).await;
        launcher.opener = opener.cloned();
        if launcher.http.is_none() {
            launcher.full_access = launcher.runs_unconfined(agent).await;
        }
        // Refused before the audit starts rather than at its first step.
        let enabled = !runner::requires_explicit_full_access(agent)
            || state.config.read().await.agents.native_enabled_for(agent);
        if !enabled {
            let language = state.config.read().await.language.clone();
            return Err(runner::native_full_access_refusal_in(agent, &language));
        }
        if launcher
            .full_level_access(agent)
            .await
            .is_some_and(|access| access.confinement != crate::core::access::Confinement::None)
        {
            let language = state.config.read().await.language.clone();
            return Err(runner::native_full_level_refusal_in(agent, &language));
        }
        let Some(id) =
            crate::http_transport::validate_connection_target(state, agent, connection_id).await?
        else {
            return Ok(launcher);
        };
        let lookup = id.clone();
        let connection = state
            .db
            .with_read_conn(move |conn| crate::db::external_api_connections::get(conn, &lookup))
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("External API connection {id} was not found"))?;
        let tokens = state.config.read().await.tokens.clone();
        let runtime = crate::http_transport::external_http_runtime(&connection, &tokens)
            .ok_or_else(|| {
                format!(
                    "External API connection {} has no endpoint configured",
                    connection.display_name
                )
            })?;
        launcher.connection = Some((connection, runtime));
        Ok(launcher)
    }

    /// Run every step on this exact model; `None` keeps the tier's.
    pub(super) fn with_model(mut self, model: Option<String>) -> Self {
        self.model = model;
        self
    }

    /// The model asked for over the agent's own tier settings: the user's exact
    /// one, else the one the named connection gives the tier.
    fn model_override(&self, tier: ModelTier) -> Option<String> {
        self.model.clone().or_else(|| {
            self.connection.as_ref().and_then(|(connection, _)| {
                crate::http_transport::connection_tier_model(connection, tier)
            })
        })
    }

    /// The connection a validation discussion must keep using after the audit.
    pub(super) fn connection_id(&self) -> Option<String> {
        self.connection
            .as_ref()
            .map(|(connection, _)| connection.id.clone())
    }

    /// The model a step asks its provider for, as [`Self::start`] resolves it.
    /// `None`: the agent's own default.
    pub(super) fn step_model(&self, agent: &AgentType, tier: ModelTier) -> Option<String> {
        let model = self.model_override(tier);
        runner::effective_model_flag(model.as_deref(), agent, tier, Some(&self.model_tiers))
    }

    /// The run's model as recorded on `audit_runs.model`: observed by any of its
    /// steps so far, else the one Settings or the named connection configure.
    pub(super) fn run_model(&self, agent: &AgentType, tier: ModelTier) -> Option<String> {
        let observed = self
            .provenance
            .lock()
            .map(|state| state.observed_models.clone())
            .unwrap_or_default();
        if !observed.is_empty() {
            return run_model_label(&observed, None);
        }
        let configured = match self.model_override(tier) {
            Some(model) => Some(model),
            None => runner::configured_model_flag(agent, tier, Some(&self.model_tiers)),
        };
        run_model_label(&[], configured.as_deref())
    }

    /// Whether stopping the agent means tripping a token rather than killing a
    /// process: an HTTP agent lives in Kronn's own tool loop, an ACP agent in a
    /// session Kronn cancels and whose process it shuts down. The PID of such a
    /// run belongs to a lifeline that does no work, so `cancel_audit` must not
    /// go looking for the agent there: killing it only made the pipeline believe
    /// the step was over while the agent kept working (KT-927, about 8 minutes).
    pub fn stops_with_token(&self) -> bool {
        self.http.is_some() || self.acp
    }

    /// Whether Kronn knows every page the run's agent read: an agent in the ACP
    /// host reports its calls as traces, an HTTP agent is only offered
    /// `AUDIT_TOOLS`, which open none.
    pub(super) fn reports_tool_inputs(&self) -> bool {
        self.acp || self.http.is_some()
    }

    /// Which live version sources this run's agent reaches (KT-1000). Read
    /// from the same `.mcp.json` the agent will be handed; `watch` says
    /// whether a dependency watch result is stored.
    pub fn version_source_inputs(
        &self,
        agent: &AgentType,
        project_path: &Path,
        project_path_str: &str,
        watch: bool,
    ) -> crate::core::version_sources::VersionSourceInputs {
        let reach = version_reach(self.http.is_some(), self.acp, self.full_access, agent);
        let context7 = reach.mcp.is_some_and(|stdio_only| {
            // Same lookup order as the runner gives Claude (KT-971 stand-in first).
            let mcp_json = crate::core::mcp_scanner::outside_agent_files_dir(project_path_str)
                .map(|dir| dir.join(".mcp.json"))
                .filter(|path| !self.acp && path.is_file())
                .unwrap_or_else(|| project_path.join(".mcp.json"));
            std::fs::read_to_string(mcp_json).is_ok_and(|raw| {
                crate::core::version_sources::context7_configured(&raw, stdio_only)
            })
        });
        crate::core::version_sources::VersionSourceInputs {
            context7,
            web: reach.web,
            watch,
        }
    }

    /// KT-2451 — where an audit's level comes from: the opener's rooms or run,
    /// and whether the opener names neither (held to Standard, as what it opens
    /// is). A human's audit has the instance's level.
    fn origin(&self) -> (crate::db::trust::TrustOrigin, bool) {
        match &self.opener {
            Some(opener) => (
                opener.clone(),
                opener.discussion_ids.is_empty() && opener.workflow_run_id.is_none(),
            ),
            None => (crate::db::trust::TrustOrigin::default(), false),
        }
    }

    /// KT-2451 — whether a CLI agent (Claude Code, Codex) runs unconfined: at
    /// the level of the audit's origin, like a workflow step. A failed read
    /// confines it.
    async fn runs_unconfined(&self, agent: &AgentType) -> bool {
        let (origin, held) = self.origin();
        if !self.full_access || held {
            return false;
        }
        let switch = self.state.config.read().await.agents.full_access_for(agent);
        let owned = agent.clone();
        self.state
            .db
            .with_read_conn(move |conn| {
                crate::core::access_launch::step_runs_unconfined(conn, &origin, &owned, switch)
            })
            .await
            .unwrap_or(false)
    }

    /// KT-2451 — a native agent starts only at Accès complet: the level of the
    /// audit's origin decides, read at each step.
    async fn full_level_access(
        &self,
        agent: &AgentType,
    ) -> Option<crate::core::access::EffectiveAccess> {
        if !runner::runs_only_at_full_access(agent) {
            return None;
        }
        let (origin, held) = self.origin();
        let owned = agent.clone();
        let full = !held
            && self
                .state
                .db
                .with_read_conn(move |conn| {
                    crate::core::access_launch::level_for(conn, &origin, &owned, false)
                })
                .await
                .is_ok_and(|level| level.0 == crate::models::TrustLevel::Full);
        crate::core::access_launch::native_step_access(agent, full)
    }

    /// Spawn the agent of one step. `project_path` is the directory the pipeline
    /// resolved and validates; an HTTP agent's file tools are scoped to it and
    /// cannot leave it. `cancel` is honoured by an HTTP or ACP agent (see
    /// `stops_with_token`), whose provider, tool loop or session no process kill
    /// can reach.
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        &self,
        agent_type: &AgentType,
        tier: ModelTier,
        project_path: &Path,
        project_path_str: &str,
        prompt: &str,
        tokens: &TokensConfig,
        cancel: Option<CancellationToken>,
        step_target: &str,
        activity: Option<crate::agents::activity::AgentActivitySink>,
    ) -> Result<AgentProcess, String> {
        // Confined where Kronn closes its writes: an HTTP agent always is.
        let full_access = self.http.is_none() && self.runs_unconfined(agent_type).await;
        // KT-2457 — read again at each step: what the prompt says of a linked
        // repository is what this launch opens.
        let (registered, linked) = super::linked_reach::plan(
            &self.state.db,
            super::linked_reach::Launch {
                project_id: self.project_id.get().map(String::as_str),
                agent: agent_type,
                work_dir: project_path,
                opener: self.opener.as_ref(),
                unconfined: full_access || runner::runs_only_at_full_access(agent_type),
            },
        )
        .await;
        // First, so a step's prompt still ends on its own directive.
        let prompt = &match &linked.prompt {
            Some(block) => format!("{block}\n{prompt}"),
            None => prompt.to_string(),
        };
        let Some(http) = &self.http else {
            let access = self.full_level_access(agent_type).await;
            let confined =
                !full_access && matches!(agent_type, AgentType::ClaudeCode | AgentType::Codex);
            let audit_docs = match confined.then(|| self.pinned_docs()).flatten() {
                Some(Ok(docs)) => {
                    // `bwrap` closes only what exists: Kronn's records come first.
                    if cfg!(target_os = "linux") && *agent_type == AgentType::Codex {
                        crate::core::kronn_state::ensure_file(project_path)?;
                        crate::core::doc_provenance::ensure_file(project_path)?;
                    }
                    Some(docs)
                }
                Some(Err(refusal)) => return Err(refusal.message()),
                None => None,
            };
            return runner::start_agent_with_config(AgentStartConfig {
                provenance: Some(self.provenance.clone()),
                activity,
                full_access,
                access: access.as_ref(),
                tier,
                model_tiers: Some(&self.model_tiers),
                model_override: self.model.as_deref(),
                // A CLI agent reaches the project through its own filesystem;
                // native tools stay absent rather than inherited by omission.
                tools: None,
                // A direct CLI is stopped by its PID and ignores the token.
                cancel_token: if self.acp { cancel } else { None },
                audit_run_id: self.run_id.get().map(String::as_str),
                user_config_project_id: self.project_id.get().map(String::as_str),
                linked_checkouts: &linked.open,
                audit_docs,
                ..AgentStartConfig::new(agent_type, project_path_str, prompt, tokens, registered)
            })
            .await;
        };
        // The resolved path, not the stored one: inside a container the stored
        // host path does not exist, and the runner reads the project's docs from it.
        let resolved = project_path.to_string_lossy();
        let model = self.model_override(tier);
        runner::start_agent_with_config(AgentStartConfig {
            provenance: Some(self.provenance.clone()),
            activity,
            full_access: true,
            tier,
            tools: Some(
                crate::api::agent_tools::KronnToolExecutor::audit_arc_for_step(
                    self.state.clone(),
                    project_path.to_path_buf(),
                    Some(step_target),
                    linked.open.clone(),
                ),
            ),
            model_tiers: Some(&self.model_tiers),
            http_endpoints: Some(&http.endpoints),
            ollama_context_overrides: Some(&http.ollama_context_overrides),
            http_request_timeout: Some(http.request_timeout),
            external_http: self.connection.as_ref().map(|(_, runtime)| runtime),
            model_override: model.as_deref(),
            cancel_token: cancel,
            ..AgentStartConfig::new(agent_type, &resolved, prompt, tokens, registered)
        })
        .await
    }
}

/// What an audit agent can reach beyond its prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionReach {
    /// `Some(stdio_only)` when the agent mounts the project's MCP servers.
    pub mcp: Option<bool>,
    /// A native web tool is available to it during an audit.
    pub web: bool,
}

/// Only what the launch code establishes: a direct Claude CLI gets the
/// project's `.mcp.json` (`--mcp-config`) and, with full access, its own web
/// tools; an ACP session gets the project's stdio servers; an HTTP agent has
/// only `AUDIT_TOOLS`. Other CLIs are not known to mount either.
pub fn version_reach(http: bool, acp: bool, full_access: bool, agent: &AgentType) -> VersionReach {
    if http {
        VersionReach {
            mcp: None,
            web: false,
        }
    } else if acp {
        VersionReach {
            mcp: Some(true),
            web: false,
        }
    } else if *agent == AgentType::ClaudeCode {
        VersionReach {
            mcp: Some(false),
            web: full_access,
        }
    } else {
        VersionReach {
            mcp: None,
            web: false,
        }
    }
}

/// How often a step without text is looked at: its tokens and its last tool can
/// move for minutes without a line arriving (an HTTP tool loop, an ACP session).
pub const ACTIVITY_TICK: Duration = Duration::from_secs(1);

/// The last tool of a step's agent, whichever channel reports it: an HTTP agent
/// writes it on its run's usage, an ACP agent on the activity sink. The usage
/// is the run's own counters, which both kinds update without a text line.
pub struct AuditActivityProbe {
    http: runner::ToolActivityProbe,
    acp: Option<tokio::sync::watch::Receiver<Option<crate::models::AgentActivity>>>,
}

impl AuditActivityProbe {
    pub fn new(
        http: runner::ToolActivityProbe,
        acp: Option<tokio::sync::watch::Receiver<Option<crate::models::AgentActivity>>>,
    ) -> Self {
        Self { http, acp }
    }

    /// The last tool call's category and the step's call count, `None`
    /// before the first.
    pub fn tool(&self) -> Option<(String, u32)> {
        let (category, calls) = self.http.read().or_else(|| {
            let activity = self.acp.as_ref()?.borrow().clone()?;
            Some((activity.category, activity.calls))
        })?;
        Some((category.as_str().to_owned(), calls))
    }

    pub(super) fn usage(&self) -> Option<runner::ReportedUsage> {
        self.http.usage()
    }
}

/// What changed in a step since it was last looked at. Polled on every text
/// line and on every `ACTIVITY_TICK`, so a tool chain without prose still moves
/// the counters; a quiet provider moves nothing.
pub struct StepActivityWatch {
    probe: AuditActivityProbe,
    agent_type: AgentType,
    seen_usage: crate::db::audit_runs::StepTokens,
    seen_tool: Option<(String, u32)>,
}

impl StepActivityWatch {
    pub fn new(probe: AuditActivityProbe, agent_type: AgentType) -> Self {
        Self {
            probe,
            agent_type,
            seen_usage: crate::db::audit_runs::StepTokens::UNKNOWN,
            seen_tool: None,
        }
    }

    /// The step's usage when it moved since the last call.
    pub fn tokens_moved(&mut self) -> Option<crate::db::audit_runs::StepTokens> {
        let reading = crate::db::audit_runs::StepTokens::from_reported(self.probe.usage())
            .inclusive_for(&self.agent_type);
        (reading.total().is_some() && reading != self.seen_usage).then(|| {
            self.seen_usage = reading;
            reading
        })
    }

    /// The last tool and the call count when either moved since the last call.
    pub fn tool_moved(&mut self) -> Option<(String, u32)> {
        let current = self.probe.tool()?;
        (self.seen_tool.as_ref() != Some(&current)).then(|| {
            self.seen_tool = Some(current.clone());
            current
        })
    }
}

/// The running step's latest actions for the details panel, by category,
/// fed by whichever pipeline runs the agent: a CLI's stream-json lines here,
/// an HTTP or ACP run's calls through its probe.
pub struct StepRecentFeed {
    local: crate::agents::activity::RecentActivity,
    probe: Option<runner::ToolActivityProbe>,
    calls: u64,
    seen: Option<crate::models::AuditRecentActivity>,
}

impl StepRecentFeed {
    /// `probe` is the run's, for an agent whose tool calls are not in its lines.
    pub fn new(probe: Option<runner::ToolActivityProbe>) -> Self {
        Self {
            local: Default::default(),
            probe,
            calls: 0,
            seen: None,
        }
    }

    /// One parsed stream-json event of a CLI agent: a tool's start counts, by
    /// its category, which is returned for the chip. Its input and the prose
    /// are never read.
    pub fn on_stream_event(
        &mut self,
        event: &runner::StreamJsonEvent,
    ) -> Option<crate::models::ActivityCategory> {
        let runner::StreamJsonEvent::ToolStart(name) = event else {
            return None;
        };
        self.calls += 1;
        let update =
            crate::agents::activity::ToolActivityUpdate::named(Some(self.calls.to_string()), name);
        self.local.apply(&update);
        update.category()
    }

    /// The current snapshot when it changed since the last call.
    pub fn moved(&mut self) -> Option<crate::models::AuditRecentActivity> {
        let mut current = self.local.snapshot();
        if current.entries.is_empty() {
            if let Some(remote) = self.probe.as_ref().and_then(|probe| probe.recent()) {
                current = remote;
            }
        }
        if current.entries.is_empty() {
            return None;
        }
        (self.seen.as_ref() != Some(&current)).then(|| {
            self.seen = Some(current.clone());
            current
        })
    }
}

/// What woke a step's read loop: a line (or the end of the stream), the idle
/// deadline, or the activity tick.
pub(super) enum StepWake {
    Line(Option<String>),
    Idle,
    Tick,
}

/// What a step's attempts cost, as their agents reported it (KT-997). Known only
/// when every attempt that ran reported one: summing over a silent attempt would
/// show a floor as the whole.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum StepCost {
    #[default]
    NoAttempt,
    Known(u64),
    Unknown,
}

impl StepCost {
    pub fn with_attempt(self, reported_usd_micros: Option<u64>) -> Self {
        match (self, reported_usd_micros) {
            (Self::Unknown, _) | (_, None) => Self::Unknown,
            (Self::NoAttempt, Some(cost)) => Self::Known(cost),
            (Self::Known(sum), Some(cost)) => Self::Known(sum.saturating_add(cost)),
        }
    }

    /// The cost to record; `None` keeps the column NULL (unknown, never 0).
    pub fn usd_micros(self) -> Option<u64> {
        match self {
            Self::Known(cost) => Some(cost),
            Self::NoAttempt | Self::Unknown => None,
        }
    }
}

/// The model a run is recorded with: the one(s) its runtime reported serving,
/// else the configured one, labelled so it never passes for an observation.
pub fn run_model_label(observed: &[String], configured: Option<&str>) -> Option<String> {
    if !observed.is_empty() {
        return Some(observed.join(" / "));
    }
    configured
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .map(|model| format!("{model} (configured)"))
}
