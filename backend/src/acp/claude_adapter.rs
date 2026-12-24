//! Adapts Claude Code's own non-interactive protocol to `AcpTransport`.
//!
//! Claude Code has no vendor ACP subcommand (verified: `claude --help` on the
//! installed CLI, 2.1.207, exposes no `acp` flag or subcommand — unlike
//! OpenCode/Gemini/Copilot/Kiro/Vibe, which are native ACP runtimes handled by
//! `AcpJsonRpcTransport`). It does support everything ACP's session lifecycle
//! needs through documented, stable flags:
//! - `--session-id <uuid>` lets the client pin a session id up front, and
//!   `--resume <uuid>` continues it — so `create_session` never has to spawn
//!   a process just to learn an id, unlike Codex.
//! - `--output-format stream-json --include-partial-messages --verbose`
//!   streams live during a turn.
//! - `--mcp-config <safe-json> --strict-mcp-config` always supplies a frozen
//!   registry: the exact authorized project set (or none), plus Kronn's own bridge.
//!   Kronn parses the local project registry to validate that shape, but
//!   never serializes secret values into argv, prompts, events, client
//!   payloads, or audit entries: an entry's env values become `${KRONN_MCP_…}`
//!   references that Claude resolves from its own process environment, and an
//!   unauthorized or credential-in-args entry is left out on its own, without
//!   falling back to the global account registry.
//!
//! There is no `--permission-prompt-tool` (or equivalent) flag in this CLI
//! version, so Claude cannot call back into Kronn mid-turn the way a native
//! ACP agent does. Permission policy is therefore computed once per session
//! by [`AcpPermissionBroker::session_policy`] and applied as static CLI flags
//! instead of a live negotiation.

use super::adapter_process::{AdapterProcess, StderrTail};
use async_trait::async_trait;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, Mutex};

use super::permission_broker::{AcpAuditEntry, AcpPermissionBroker, AcpSessionScope};
use super::{
    AcpAgent, AcpCapability, AcpConfigOption, AcpError, AcpInitialize, AcpNegotiatedCapabilities,
    AcpSessionEvent, AcpSessionTarget, AcpTransport,
};
use crate::agents::runner::{
    parse_claude_stream_line, AdapterLaunchOptions, SpawnIo, StreamJsonEvent,
};

/// The Claude in Chrome extension's tools, allowed for a `chrome` step.
const CHROME_TOOLS: &str = "mcp__claude-in-chrome__*";

/// Whether a stream-json line is the `init` event and, if so, whether it lists
/// the Claude in Chrome extension as a connected MCP server.
fn chrome_connected_in_init(line: &str) -> Option<bool> {
    let event: serde_json::Value = serde_json::from_str(line).ok()?;
    if event.get("type")?.as_str()? != "system" || event.get("subtype")?.as_str()? != "init" {
        return None;
    }
    Some(
        event
            .get("mcp_servers")
            .and_then(|servers| servers.as_array())
            .is_some_and(|servers| {
                servers.iter().any(|server| {
                    server.get("name").and_then(|name| name.as_str()) == Some("claude-in-chrome")
                        && server.get("status").and_then(|status| status.as_str())
                            == Some("connected")
                })
            }),
    )
}

/// A `chrome` step whose browser Claude cannot reach fails rather than end
/// green without having opened a page.
fn chrome_not_connected() -> AcpError {
    AcpError::Transport(
        "The owner's browser is not connected: Claude's init event does not list \
         `claude-in-chrome` as connected. Open Chrome with the Claude in Chrome \
         extension signed in, then run the step again."
            .into(),
    )
}

pub struct ClaudeAcpAdapter {
    program: String,
    cwd: Mutex<Option<PathBuf>>,
    model: Option<String>,
    reasoning_effort: Option<String>,
    broker: AcpPermissionBroker,
    allowed_tools: Mutex<Vec<String>>,
    project_mcp_config: Mutex<String>,
    /// Values of the references in `project_mcp_config`, for the CLI's env.
    project_mcp_env: Mutex<Vec<(String, String)>>,
    discussion_id: Option<String>,
    has_run_before: AtomicBool,
    /// Claude's conversation store; `None` reads the CLI's own location.
    claude_projects: Option<PathBuf>,
    process: AdapterProcess,
    launch: AdapterLaunchOptions,
}

impl ClaudeAcpAdapter {
    /// Runs `program` instead of the vendor CLI.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn with_program(mut self, program: &std::path::Path) -> Self {
        self.program = program.to_string_lossy().into_owned();
        self
    }

    /// Probes this conversation store instead of the real one.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_claude_projects_dir(mut self, projects: &std::path::Path) -> Self {
        self.claude_projects = Some(projects.to_path_buf());
        self
    }

    pub fn new(
        model: Option<String>,
        reasoning_effort: Option<String>,
        full_access: bool,
        discussion_id: Option<String>,
        scope: AcpSessionScope,
    ) -> Self {
        Self {
            program: "claude".to_owned(),
            cwd: Mutex::new(None),
            model,
            reasoning_effort,
            broker: AcpPermissionBroker::scoped(full_access, scope),
            allowed_tools: Mutex::new(Vec::new()),
            project_mcp_config: Mutex::new(r#"{"mcpServers":{}}"#.into()),
            project_mcp_env: Mutex::new(Vec::new()),
            discussion_id,
            has_run_before: AtomicBool::new(false),
            claude_projects: None,
            process: AdapterProcess::default(),
            launch: AdapterLaunchOptions::default(),
        }
    }

    pub(crate) fn with_launch_options(mut self, launch: AdapterLaunchOptions) -> Self {
        self.launch = launch;
        self
    }

    /// Test-only: drive a fixture script instead of the real `claude` binary.
    #[cfg(any(test, feature = "test-support"))]
    pub fn new_with_program(
        program: impl Into<String>,
        model: Option<String>,
        full_access: bool,
    ) -> Self {
        Self {
            program: program.into(),
            ..Self::new(
                model,
                None,
                full_access,
                None,
                AcpSessionScope::new(None, "test"),
            )
        }
    }

    /// Audit trail of the (static, pre-session) permission policy decision.
    pub fn permission_audit_log(&self) -> Vec<AcpAuditEntry> {
        self.broker.audit_log()
    }
}

/// A name as Claude Code writes it in a tool name: every character outside
/// `[A-Za-z0-9_-]` becomes `_` ("github work" → "github_work").
fn claude_tool_name(name: &str) -> String {
    crate::agents::tool_trace::claude_tool_segment(name)
}

#[async_trait]
impl AcpTransport for ClaudeAcpAdapter {
    async fn initialize(
        &self,
        request: AcpInitialize,
    ) -> Result<AcpNegotiatedCapabilities, AcpError> {
        *self.cwd.lock().await = Some(PathBuf::from(&request.cwd));
        let mut servers = self.broker.authorize_mcp_servers(request.mcp_servers);
        // The runner supplies its internal bridge plus the project registry,
        // which may contain that same declaration. Authorization is a set.
        servers.sort_by(|left, right| left.id.cmp(&right.id));
        servers.dedup_by(|left, right| left.id == right.id);
        // Kronn supplies its own bridge below; the synced copy may point at the
        // host-visible script (Docker) and must not void the project's servers.
        let project_servers = servers
            .iter()
            .filter(|server| server.id != "kronn-internal")
            .count();
        // Keep each entry the broker authorized, on its own: one refused entry
        // must not cost the project its other servers (KT-1003). Env values
        // become references, resolved from this launch's environment only.
        let mut mcp_env = Vec::new();
        let mut file = crate::core::mcp_scanner::McpJsonFile {
            mcp_servers: Default::default(),
        };
        if project_servers > 0 {
            if let Some(read) = crate::core::mcp_scanner::read_mcp_json(&request.cwd) {
                for (id, mut entry) in read.mcp_servers {
                    let authorized = id != "kronn-internal"
                        && entry.url.is_none()
                        && servers.iter().any(|server| {
                            server.id == id
                                && entry.command.as_deref() == Some(server.command.as_str())
                                && entry.args.as_deref().unwrap_or_default() == server.args
                        })
                        && !entry
                            .args
                            .as_deref()
                            .is_some_and(crate::core::mcp_scanner::mcp_args_carry_secret);
                    if !authorized {
                        continue;
                    }
                    let (references, values) =
                        crate::core::mcp_secret_refs::entry_as_references(&id, &entry.env);
                    entry.env = references;
                    mcp_env.extend(values);
                    file.mcp_servers.insert(id, entry);
                }
            }
        }
        // Always supply a strict registry, even when absent/invalid/refused.
        // Freeze the exact authorized snapshot: passing its path would allow
        // a replacement between negotiation and CLI startup to widen scope.
        // A step that declared no Kronn tool mounts no bridge (KT-908).
        let bridge_declared = self
            .launch
            .step_tools
            .as_ref()
            .is_none_or(|tools| !tools.kronn_internal.is_empty());
        if self.launch.worker_context.is_none()
            && bridge_declared
            && !self.broker.audit_excludes("kronn-internal")
        {
            // This is Kronn's own executable, not a user/project declaration.
            // Keep room tools available even without a project, just as the
            // Codex adapter does, without restoring any global MCP registry.
            let launch = crate::agents::runner::disc_introspection_mcp_command().ok_or_else(|| {
                AcpError::Transport("Claude ACP internal bridge is unavailable; repair the Kronn installation or check the configured bridge executable/script".into())
            })?;
            let mut launch = launch;
            let mut allowed = Vec::new();
            if let Some(tools) = &self.launch.step_tools {
                launch
                    .args
                    .push(crate::agents::runner::step_tools_bridge_arg(tools));
                allowed = tools.kronn_internal.clone();
            }
            let bridge = crate::acp::AcpMcpServer {
                id: "kronn-internal".into(),
                command: launch.command.clone(),
                args: launch.args.clone(),
                allowed_tools: allowed,
            };
            self.broker.register_trusted_mcp_server(&bridge);
            servers.retain(|server| server.id != bridge.id);
            servers.push(bridge);
            file.mcp_servers.insert(
                "kronn-internal".into(),
                crate::core::mcp_scanner::McpServerEntry {
                    command: Some(launch.command),
                    args: Some(launch.args),
                    url: None,
                    env: launch.env,
                },
            );
        }
        *self.project_mcp_env.lock().await = mcp_env;
        *self.project_mcp_config.lock().await = serde_json::to_string(&file)
            .map_err(|_| AcpError::Transport("Cannot serialize scoped Claude MCP config".into()))?;
        let mut allowed_tools = Vec::new();
        // The direct route's rule: below full access only Kronn's own tools are
        // approved up front; a project server's tools are not.
        let full_access = self.broker.full_access();
        for server in servers.into_iter().filter(|server| {
            crate::agents::runner::claude_preapproves_mcp_server(full_access, &server.id)
        }) {
            let name = claude_tool_name(&server.id);
            if server.allowed_tools.is_empty() {
                allowed_tools.push(format!("mcp__{name}__*"));
            } else {
                allowed_tools.extend(
                    server
                        .allowed_tools
                        .iter()
                        .map(|tool| format!("mcp__{name}__{}", claude_tool_name(tool))),
                );
            }
        }
        *self.allowed_tools.lock().await = allowed_tools;
        let capabilities = [
            AcpCapability::Sessions,
            AcpCapability::Streaming,
            AcpCapability::Cancellation,
            AcpCapability::Resume,
            AcpCapability::McpInjection,
        ]
        .into_iter()
        .collect();
        Ok(AcpNegotiatedCapabilities {
            protocol_version: 1,
            capabilities,
        })
    }

    async fn create_session(&self) -> Result<AcpSessionTarget, AcpError> {
        // Claude lets the client pin a session id up front (`--session-id`).
        // No process is spawned here; the id becomes real Claude state on the
        // next `prompt` call.
        let target = AcpSessionTarget::new(AcpAgent::ClaudeCode, uuid::Uuid::new_v4().to_string())?;
        self.broker
            .bind_protocol_session(&target.session_id)
            .map_err(AcpError::Transport)?;
        Ok(target)
    }

    async fn config_options(&self) -> Vec<AcpConfigOption> {
        // Claude has no session-config-options catalogue: `--model` is a
        // direct CLI flag resolved once at adapter construction, never
        // discovered from a session response.
        Vec::new()
    }

    async fn set_config_option(
        &self,
        _target: &AcpSessionTarget,
        _config_id: &str,
        _value_id: &str,
    ) -> Result<(), AcpError> {
        Ok(())
    }

    async fn resume_session(&self, target: &AcpSessionTarget) -> Result<(), AcpError> {
        // Claude purges transcripts after 30 days by default, and `--resume`
        // of a purged one fails the turn: the runner then starts a fresh
        // session with the full history. The host negotiates (sets `cwd`)
        // before any resume.
        if let Some(cwd) = self.cwd.lock().await.clone() {
            let projects = self
                .claude_projects
                .clone()
                .or_else(crate::agents::runner::claude_projects_dir);
            let stored = projects.is_some_and(|projects| {
                crate::agents::runner::claude_session_is_stored(&projects, &cwd, &target.session_id)
            });
            if !stored {
                return Err(AcpError::SessionNotFound);
            }
        }
        // Claude has no separate "load without prompting" call: `--resume`
        // only takes effect on the next actual `prompt` turn. Marking this
        // now covers both an in-process resume and a cross-restart one (the
        // caller reconstructs the adapter, then calls `resume_session` before
        // the first `prompt`).
        self.broker
            .bind_protocol_session(&target.session_id)
            .map_err(AcpError::Transport)?;
        self.has_run_before.store(true, Ordering::SeqCst);
        Ok(())
    }

    async fn prompt(
        &self,
        target: &AcpSessionTarget,
        prompt: &str,
        events: mpsc::Sender<AcpSessionEvent>,
    ) -> Result<(), AcpError> {
        let cancel = self.process.begin_turn();
        cancel.check_active()?;
        let cwd = self.cwd.lock().await.clone().ok_or_else(|| {
            AcpError::Transport("Claude ACP adapter prompted before initialize".into())
        })?;
        let resuming = self.has_run_before.swap(true, Ordering::SeqCst);

        let mut args: Vec<String> = self.launch.worker_args.clone().unwrap_or_else(|| {
            vec![
                "--print".into(),
                "--output-format".into(),
                "stream-json".into(),
                "--verbose".into(),
                "--include-partial-messages".into(),
            ]
        });
        crate::agents::runner::hold_claude_setting_sources(&mut args, self.broker.full_access());
        if self.launch.ignore_user_config {
            crate::core::agent_user_config::apply_to_args(
                &crate::models::AgentType::ClaudeCode,
                &mut args,
            );
        }
        args.push(if resuming {
            "--resume".into()
        } else {
            "--session-id".into()
        });
        args.push(target.session_id.clone());
        if let Some(model) = &self.model {
            args.push("--model".into());
            args.push(model.clone());
        }
        if let Some(effort) = &self.reasoning_effort {
            args.push("--effort".into());
            args.push(effort.clone());
        }
        if self.launch.worker_context.is_none() {
            args.push("--mcp-config".into());
            args.push(self.project_mcp_config.lock().await.clone());
            args.push("--strict-mcp-config".into());
        }
        let mut allowed_tools = self.allowed_tools.lock().await.clone();
        if self.launch.chrome {
            // The owner's browser through the Claude in Chrome extension; its
            // MCP server comes with the flag, outside `--strict-mcp-config`.
            args.push("--chrome".into());
            allowed_tools.push(CHROME_TOOLS.into());
        }
        if self.launch.worker_context.is_none() && !allowed_tools.is_empty() {
            // One `=` argument: the CLI refuses a separate value it could take for a prompt.
            args.push(format!("--allowedTools={}", allowed_tools.join(",")));
        }
        if self.broker.session_policy().claude_skip_permissions {
            args.push("--dangerously-skip-permissions".into());
        }
        let mut mcp_env = if self.launch.worker_context.is_none() {
            self.project_mcp_env.lock().await.clone()
        } else {
            Vec::new()
        };
        if let Some(tools) = &self.launch.step_tools {
            // Only the declared built-in tools, and no skill listing.
            args.push("--tools".into());
            args.push(tools.cli.join(","));
            args.push("--disable-slash-commands".into());
            if !tools.kronn_internal.is_empty() {
                // Declared Kronn tools arrive with their schemas, not deferred.
                mcp_env.push(("ENABLE_TOOL_SEARCH".into(), "false".into()));
            }
        }
        let mut child = crate::agents::runner::try_spawn_granted(
            &self.program,
            None,
            &args,
            &cwd,
            "ANTHROPIC_API_KEY",
            self.launch.api_key.as_deref(),
            SpawnIo::Adapter(&mcp_env),
            self.discussion_id.as_deref(),
            self.launch.worker_context.as_ref(),
            self.launch.room_agent_context.as_ref(),
            self.launch.workflow_step_context.as_ref(),
            self.launch.audit_run_id.as_deref(),
            &self.launch.github_env,
            self.launch.bridge_token.as_deref(),
            self.launch.priority,
            self.broker.full_access(),
            &self.launch.run_artifacts,
            None,
            // A Claude launch never runs under Kronn's Codex profile.
            &Ok(Default::default()),
        )?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| AcpError::Transport("claude stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AcpError::Transport("claude stdout unavailable".into()))?;
        let stderr = StderrTail::capture(child.stderr.take());
        self.process.install(child, &cancel).await?;
        if let Err(error) = stdin.write_all(prompt.as_bytes()).await {
            return Err(self
                .process
                .prompt_write_failure("claude", "write claude prompt", error, &cancel, stderr)
                .await);
        }
        if let Err(error) = stdin.shutdown().await {
            return Err(self
                .process
                .prompt_write_failure(
                    "claude",
                    "close claude prompt stdin",
                    error,
                    &cancel,
                    stderr,
                )
                .await);
        }
        drop(stdin);

        let mut lines = crate::agents::runner::lossy_lines(stdout);
        let mut failure: Option<crate::agents::runner::StreamJsonFailure> = None;
        let mut tool_calls: u64 = 0;
        // The model's own text as it was streamed: a recovered final answer is
        // emitted only when it is not already its end.
        let mut streamed_answer = String::new();
        // A line the CLI wrote itself (`<synthetic>`, an API error) was seen
        // in the turn: an `is_error` result is then never recovered as an
        // answer, even when its `result` repeats that line.
        let mut cli_line_seen = false;
        // The model's text since its last tool call: the final message as far
        // as it was streamed, which the result may complete.
        let mut final_message = String::new();
        let mut chrome_connected = false;
        let mut text_blocks = crate::agents::runner::TextBlockJoiner::default();
        // KT-1975 — the plugins as launched, so a failed call names its own fix.
        let mut traces =
            serde_json::from_str::<serde_json::Value>(&self.project_mcp_config.lock().await)
                .map(|config| crate::agents::tool_trace::ClaudeTraceReader::with_plugins(&config))
                .unwrap_or_default();
        loop {
            match cancel.next_line(&mut lines).await {
                Ok(Some(line)) => {
                    if self.launch.chrome {
                        match chrome_connected_in_init(&line) {
                            Some(true) => chrome_connected = true,
                            // Stop at `init`: the turn would cost a whole
                            // answer only to say it cannot reach the browser.
                            Some(false) => {
                                // The child may have exited already: stopping it
                                // cannot fail the step for another reason.
                                let _ = self.process.cancel().await;
                                stderr.discard("claude").await;
                                return Err(chrome_not_connected());
                            }
                            None => {}
                        }
                    }
                    if let Some(report) =
                        crate::core::network_outage::claude_transport_failure(&line)
                    {
                        let _ = events
                            .send(AcpSessionEvent::ProviderUnreachable(report))
                            .await;
                    }
                    for trace in traces.read(&line) {
                        // A plugin that failed to start opened no call to close.
                        let start_failure = trace
                            .id
                            .starts_with(crate::agents::tool_trace::PLUGIN_START_ID_PREFIX);
                        if !start_failure
                            && matches!(
                                trace.status.as_deref(),
                                Some("completed" | "failed" | "cancelled")
                            )
                        {
                            let _ = events
                                .send(AcpSessionEvent::ToolCallEnded {
                                    id: Some(trace.id.clone()),
                                })
                                .await;
                        }
                        let _ = events.send(AcpSessionEvent::ToolTrace(trace)).await;
                    }
                    if let Some(model) = crate::agents::provenance::claude_observed_model(&line) {
                        let _ = events.send(AcpSessionEvent::ModelObserved(model)).await;
                    }
                    if let Some(session_id) = crate::agents::provenance::claude_session_id(&line) {
                        let _ = events
                            .send(AcpSessionEvent::CliSessionObserved(session_id))
                            .await;
                    }
                    let cli_authored = crate::agents::runner::claude_line_is_cli_authored(&line);
                    match parse_claude_stream_line(&line) {
                        StreamJsonEvent::Text(text) => {
                            let text = text_blocks.join(text);
                            // A line the CLI wrote (an API error) is shown, never
                            // counted as the model's answer.
                            if cli_authored {
                                cli_line_seen = true;
                            } else {
                                streamed_answer.push_str(&text);
                                final_message.push_str(&text);
                            }
                            let _ = events.send(AcpSessionEvent::TextDelta(text)).await;
                        }
                        StreamJsonEvent::Usage {
                            input_tokens,
                            output_tokens,
                            prompt_cache,
                            cost_usd,
                        } => {
                            let _ = events
                                .send(AcpSessionEvent::Usage {
                                    input_tokens,
                                    output_tokens,
                                    prompt_cache,
                                })
                                .await;
                            if let Some(usd_micros) =
                                cost_usd.and_then(crate::agents::chat_codec::usd_to_micros)
                            {
                                let _ = events.send(AcpSessionEvent::Cost { usd_micros }).await;
                            }
                        }
                        StreamJsonEvent::ToolStart(name) => {
                            // The final answer is the text after the last
                            // tool: only a tool starts it over, never the end
                            // of a text block (which also arrives as ToolEnd).
                            final_message.clear();
                            tool_calls += 1;
                            let _ = events
                                .send(AcpSessionEvent::ToolActivity(
                                    crate::agents::activity::ToolActivityUpdate::named(
                                        Some(tool_calls.to_string()),
                                        &name,
                                    ),
                                ))
                                .await;
                            let _ = events
                                .send(AcpSessionEvent::ToolCall { id: None, name })
                                .await;
                        }
                        // A tool's input is never read: nothing of it is shown,
                        // but it is the runtime at work.
                        StreamJsonEvent::ToolInputDelta(_) => {
                            let _ = events.send(AcpSessionEvent::Activity).await;
                        }
                        StreamJsonEvent::ToolEnd => {
                            text_blocks.block_ended();
                            let _ = events.send(AcpSessionEvent::Activity).await;
                        }
                        StreamJsonEvent::TerminalError(terminal_failure) => {
                            failure = Some(terminal_failure);
                        }
                        // The adapter carries its own ACP session identity. A
                        // valid line shown to no one (thinking, keepalive) still
                        // proves the run alive to its inactivity watchdog.
                        StreamJsonEvent::SessionId(_) | StreamJsonEvent::Skip => {
                            if crate::agents::activity::is_reasoning_frame(&line) {
                                let _ = events.send(AcpSessionEvent::Thought).await;
                            } else if crate::acp::is_runtime_frame(&line) {
                                let _ = events.send(AcpSessionEvent::Activity).await;
                            }
                        }
                    }
                }
                Ok(None) => break,
                Err(error) => {
                    return Err(stderr
                        .into_error("claude", format!("read claude stdout: {error}"))
                        .await);
                }
            }
        }

        let status = self.process.wait(&cancel).await?;

        // A turn that ended (`terminal_reason=completed`) with a final answer
        // and no HTTP status is not a failed turn, whatever `is_error` says:
        // Claude Code flagged real finished steps that way ("[Agent provider
        // error]" with the agent's own final text) and the run went Failed
        // after the work was done. The answer is kept and the flag is logged.
        if !cli_line_seen && failure.as_ref().is_some_and(completed_with_answer) {
            if let Some(failure) = failure.take() {
                tracing::warn!(
                    "Claude result flagged is_error although the turn completed; keeping its answer"
                );
                send_final_answer(
                    failure,
                    &final_message,
                    &streamed_answer,
                    &mut text_blocks,
                    &events,
                )
                .await;
            }
        } else if let Some(mut failure) = failure {
            // A result that gave no reason: Claude's stderr usually has it.
            if failure.text == crate::agents::runner::CLAUDE_UNSUCCESSFUL_RESULT {
                if let Some(reason) = stderr.reason("claude").await {
                    failure.text = reason;
                }
            }
            if failure.is_provider_error() {
                return Err(AcpError::Transport(failure.user_message()));
            }
            // KT-2338 — no provider refused anything: the answer given so far
            // is kept, and the error says why the turn stopped.
            let notice = failure.stop_notice();
            if failure.text_is_result && !cli_line_seen {
                send_final_answer(
                    failure,
                    &final_message,
                    &streamed_answer,
                    &mut text_blocks,
                    &events,
                )
                .await;
            }
            return Err(AcpError::Transport(notice));
        } else if !status.success() {
            return Err(stderr
                .into_error("claude", format!("claude exited with status {status}"))
                .await);
        }
        if self.launch.chrome && !chrome_connected {
            // The agent would answer that it cannot reach the browser and the
            // step would end green without having opened a page.
            return Err(chrome_not_connected());
        }
        stderr.discard("claude").await;
        let _ = events.send(AcpSessionEvent::Completed).await;
        Ok(())
    }

    async fn cancel(&self, _target: &AcpSessionTarget) -> Result<(), AcpError> {
        self.process.cancel().await
    }

    async fn shutdown(&self) -> Result<(), AcpError> {
        self.process.cancel().await
    }
}

/// Emits the answer a result carries, once, after what was already streamed,
/// then the turn's usage and cost.
async fn send_final_answer(
    failure: crate::agents::runner::StreamJsonFailure,
    final_message: &str,
    streamed_answer: &str,
    text_blocks: &mut crate::agents::runner::TextBlockJoiner,
    events: &mpsc::Sender<AcpSessionEvent>,
) {
    // Earlier progress is no answer: the final one reaches the
    // step once, after it, unless the deltas already ended with it.
    // A final message cut mid-stream (an envelope's opening marker
    // and half its JSON) is completed, never repeated: a second
    // marker would make the envelope unreadable.
    let streamed_part = final_message.trim_start();
    let rest = failure
        .text
        .strip_prefix(streamed_part)
        .filter(|_| !streamed_part.is_empty());
    if let Some(rest) = rest {
        // The rest continues the streamed message, even after its
        // block stopped: no block separator, or a cut inside a
        // JSON string would carry two newlines into the value.
        if !rest.is_empty() {
            let _ = events
                .send(AcpSessionEvent::TextDelta(rest.to_string()))
                .await;
        }
    } else if !streamed_answer.trim_end().ends_with(failure.text.trim()) {
        text_blocks.block_ended();
        let text = text_blocks.join(failure.text);
        let _ = events.send(AcpSessionEvent::TextDelta(text)).await;
    }
    // The result carries the turn's totals, as a successful one does.
    if failure.input_tokens > 0 || failure.output_tokens > 0 {
        let _ = events
            .send(AcpSessionEvent::Usage {
                input_tokens: failure.input_tokens,
                output_tokens: failure.output_tokens,
                prompt_cache: failure.prompt_cache,
            })
            .await;
    }
    if let Some(usd_micros) = failure
        .cost_usd
        .and_then(crate::agents::chat_codec::usd_to_micros)
    {
        let _ = events.send(AcpSessionEvent::Cost { usd_micros }).await;
    }
}

/// Whether an `is_error` result is a finished turn: it says `completed`, carries
/// no HTTP status, and its text is the model's final answer (the result's own
/// `result`, never a diagnostic from `errors` or `message`, nor a progress
/// delta streamed earlier) and no quota refusal nor known provider error
/// (overload, auth).
fn completed_with_answer(failure: &crate::agents::runner::StreamJsonFailure) -> bool {
    failure.terminal_reason.as_deref() == Some("completed")
        && failure.api_error_status.is_none()
        && failure.text_is_result
        && !crate::core::quota_text::is_quota_refusal(&failure.text)
        && !crate::agents::runner::is_known_provider_error_text(&failure.text)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::acp::{AcpHost, AcpPermissionVerdict};

    fn init_request(cwd: &str) -> AcpInitialize {
        AcpInitialize {
            protocol_version: 1,
            cwd: cwd.into(),
            mcp_servers: vec![],
        }
    }

    /// A fixture "claude" that: on the first invocation (no `--resume`)
    /// prints one stream-json text delta + a success result. On an
    /// invocation carrying `--resume` (a substring of the whole arg list),
    /// prints a different delta so the test can distinguish create vs
    /// resume. Every other flag the adapter passes (`--print`,
    /// `--output-format`, `--session-id <uuid>`, …) is simply ignored, the
    /// way a real shell script would.
    const FIXTURE_BODY: &str = r#"
        # Match the CLI's stdin contract before emitting a completed response.
        # Exiting early races the adapter's write, especially under coverage.
        cat >/dev/null
        printf '%s\n' '{"type":"assistant","message":{"model":"fixture-claude-model","content":[]}}'
        case "$*" in
          *--resume*)
            printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"resumed"}}}'
            ;;
          *)
            printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"created"}}}'
            ;;
        esac
        printf '%s\n' '{"type":"result","subtype":"success","usage":{"input_tokens":1,"output_tokens":2}}'
        "#;

    async fn drain(mut rx: mpsc::Receiver<AcpSessionEvent>) -> Vec<AcpSessionEvent> {
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        events
    }

    #[tokio::test]
    async fn create_then_prompt_uses_session_id_then_resume_uses_resume_flag() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), FIXTURE_BODY);
        let adapter = std::sync::Arc::new(ClaudeAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            ..ClaudeAcpAdapter::new(
                None,
                None,
                false,
                None,
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-secret"),
            )
        });
        let mut host = AcpHost::new(1, adapter.clone());
        host.negotiate(AcpInitialize {
            protocol_version: 1,
            cwd: dir.path().to_string_lossy().into_owned(),
            mcp_servers: vec![crate::acp::AcpMcpServer {
                id: "private".into(),
                command: "private-server".into(),
                args: vec![],
                allowed_tools: vec![],
            }],
        })
        .await
        .unwrap();
        let target = host.create_session().await.unwrap();
        assert_eq!(target.agent, AcpAgent::ClaudeCode);
        assert!(!target.session_id.trim().is_empty());

        // Exceed pipe capacity so a fixture that exits without reading stdin
        // fails reliably instead of occasionally racing a short prompt write.
        let prompt = "large prompt with unicode: é🙂\n".repeat(32_768);

        // First turn: no prior run, so `--session-id` is used, not `--resume`.
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, &prompt, tx)
            .await
            .unwrap_or_else(|error| panic!("first prompt failed: {error}"));
        let events = drain(rx).await;
        assert!(events.contains(&AcpSessionEvent::TextDelta("created".into())));
        assert!(events.contains(&AcpSessionEvent::Completed));
        assert!(events.contains(&AcpSessionEvent::ModelObserved(
            "fixture-claude-model".into()
        )));

        // Second turn: has_run_before is now true, so `--resume` is used.
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, &prompt, tx)
            .await
            .unwrap_or_else(|error| panic!("second prompt failed: {error}"));
        let events = drain(rx).await;
        assert!(events.contains(&AcpSessionEvent::TextDelta("resumed".into())));
    }

    /// KT-795 — cache counts and the completed tool input reach the ACP events.
    #[tokio::test]
    async fn prompt_reports_cache_usage_and_the_completed_tool_target() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            crate::acp::test_support::CLAUDE_TURN_WITH_CACHE,
        );
        let adapter = std::sync::Arc::new(ClaudeAcpAdapter::new_with_program(
            fixture.to_string_lossy(),
            None,
            false,
        ));
        let mut host = AcpHost::new(1, adapter);
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "orchestrate", tx).await.unwrap();
        let events = drain(rx).await;

        let tool_call = events
            .iter()
            .position(|event| {
                *event
                    == AcpSessionEvent::ToolCall {
                        id: None,
                        name: "Read".into(),
                    }
            })
            .expect("tool call reported");
        // The call reaches the live views as its category only.
        assert!(
            events
                .iter()
                .skip(tool_call.saturating_sub(1))
                .any(|event| matches!(
                    event,
                    AcpSessionEvent::ToolActivity(update)
                        if update.category() == Some(crate::models::ActivityCategory::Read)
                )),
            "{events:?}"
        );
        assert!(events.contains(&AcpSessionEvent::Usage {
            input_tokens: 48,
            output_tokens: 21_545,
            prompt_cache: crate::agents::runner::PromptCacheUsage {
                cached_prompt_tokens: Some(1_554_330),
                cache_write_prompt_tokens: Some(80_271),
            },
        }));
        assert!(events.contains(&AcpSessionEvent::ModelObserved(
            "claude-opus-5-5-20260915".into()
        )));
    }

    /// KT-1975 — a plugin whose browser would not start said why only in its
    /// answer; the turn's trace of that call carries it.
    #[tokio::test]
    async fn a_failed_plugin_call_reaches_the_turn_with_its_diagnostic() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            r#"
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"fixture-session","model":"claude-opus-5-5","mcp_servers":[{"name":"Playwright","status":"connected"}]}'
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_pw","name":"mcp__Playwright__browser_navigate","input":{"url":"file:///fixture/page.html"}}]}}'
printf '%s\n' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_pw","is_error":true,"content":[{"type":"text","text":"Error: Browser \"chrome-for-testing\" is not installed. Run `npx @playwright/mcp install-browser chrome-for-testing` to install"}]}]}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"The browser is missing."}}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":3,"output_tokens":5}}'
"#,
        );
        let adapter = std::sync::Arc::new(ClaudeAcpAdapter::new_with_program(
            fixture.to_string_lossy(),
            None,
            false,
        ));
        let mut host = AcpHost::new(1, adapter);
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "open the page", tx).await.unwrap();
        let events = drain(rx).await;
        let failed = events
            .iter()
            .find_map(|event| match event {
                AcpSessionEvent::ToolTrace(trace) if trace.status.as_deref() == Some("failed") => {
                    Some(trace)
                }
                _ => None,
            })
            .expect("the failed call's trace");
        let error = failed.error.as_deref().expect("its diagnostic");
        assert!(
            error.contains("Browser \"chrome-for-testing\" is not installed"),
            "{error}"
        );
        assert!(events.iter().any(|event| matches!(
            event,
            AcpSessionEvent::TextDelta(text) if text.contains("The browser is missing.")
        )));
    }

    /// KT-1975 — a plugin that failed to start made no call; the turn lists
    /// it under its own name, saying the CLI gave no detail.
    #[tokio::test]
    async fn a_plugin_that_failed_to_start_reaches_the_turn_without_a_call() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            r#"
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"fixture-session","model":"claude-opus-5-5","mcp_servers":[{"name":"Chrome DevTools","status":"failed","source":"dynamic"},{"name":"kronn-internal","status":"connected","source":"dynamic"}]}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"No browser here."}}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":3,"output_tokens":5}}'
"#,
        );
        let adapter = std::sync::Arc::new(ClaudeAcpAdapter::new_with_program(
            fixture.to_string_lossy(),
            None,
            false,
        ));
        let mut host = AcpHost::new(1, adapter);
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "open the page", tx).await.unwrap();
        let events = drain(rx).await;
        let traces: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                AcpSessionEvent::ToolTrace(trace) => Some(trace),
                _ => None,
            })
            .collect();
        assert_eq!(traces.len(), 1, "{events:?}");
        assert_eq!(traces[0].name.as_deref(), Some("mcp__Chrome_DevTools"));
        assert_eq!(traces[0].status.as_deref(), Some("failed"));
        assert_eq!(traces[0].error, None, "Claude gives only the status");
        assert!(
            !events
                .iter()
                .any(|event| matches!(event, AcpSessionEvent::ToolCallEnded { .. })),
            "no call was opened: {events:?}"
        );
    }

    /// KT-1975 — the install Playwright names is its latest release's; the
    /// turn names the install of the version the project's server runs.
    #[tokio::test]
    async fn a_missing_playwright_browser_names_the_pinned_install_in_the_turn() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"Playwright":{"command":"npx","args":["-y","@playwright/mcp@0.0.86","--browser","chromium"]}}}"#,
        )
        .unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            r#"
cat >/dev/null
printf '%s\n' '{"type":"system","subtype":"init","session_id":"fixture-session","model":"claude-opus-5-5"}'
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"toolu_pw","name":"mcp__Playwright__browser_navigate","input":{}}]}}'
printf '%s\n' '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu_pw","is_error":true,"content":"Error: Browser \"chrome-for-testing\" is not installed. Run `npx @playwright/mcp install-browser chrome-for-testing` to install"}]}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"Missing."}}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"usage":{"input_tokens":3,"output_tokens":5}}'
"#,
        );
        let adapter = std::sync::Arc::new(ClaudeAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            ..ClaudeAcpAdapter::new(
                None,
                None,
                false,
                None,
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-browser"),
            )
        });
        let mut host = AcpHost::new(1, adapter);
        host.negotiate(AcpInitialize {
            protocol_version: 1,
            cwd: dir.path().to_string_lossy().into_owned(),
            mcp_servers: vec![crate::acp::AcpMcpServer {
                id: "Playwright".into(),
                command: "npx".into(),
                args: ["-y", "@playwright/mcp@0.0.86", "--browser", "chromium"]
                    .map(String::from)
                    .to_vec(),
                allowed_tools: vec![],
            }],
        })
        .await
        .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "open the page", tx).await.unwrap();
        let error = drain(rx)
            .await
            .into_iter()
            .find_map(|event| match event {
                AcpSessionEvent::ToolTrace(trace) => trace.error,
                _ => None,
            })
            .expect("the failed call's diagnostic");
        assert!(
            error
                .contains("Run `npx -y @playwright/mcp@0.0.86 install-browser chrome-for-testing`"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn prompt_forwards_resolved_effort_to_the_cli() {
        let dir = tempfile::tempdir().unwrap();
        let argv = dir.path().join("argv.txt");
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), &format!(
            "printf '%s\\n' \"$*\" > '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\"}}'",
            argv.display(),
        ));
        let adapter = ClaudeAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            ..ClaudeAcpAdapter::new(
                Some("sonnet".into()),
                Some("high".into()),
                false,
                None,
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "effort"),
            )
        };
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, _rx) = mpsc::channel(16);
        host.prompt(&target, "hello", tx).await.unwrap();
        let args = std::fs::read_to_string(argv).unwrap();
        assert!(args.contains("--effort high"), "argv: {args}");
    }

    #[tokio::test]
    async fn resume_session_forces_the_resume_flag_even_before_any_prompt() {
        // Simulates a Kronn restart: a fresh adapter, immediately resumed
        // (the caller already knows a prior session id from durable state),
        // then prompted — must use `--resume`, not `--session-id`, on the
        // very first subprocess invocation.
        let dir = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), FIXTURE_BODY);
        let adapter = ClaudeAcpAdapter::new_with_program(fixture.to_string_lossy(), None, false)
            .with_claude_projects_dir(store.path());
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        store_transcript(store.path(), dir.path(), &target.session_id);
        host.resume_session(&target).await.unwrap();

        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "hello", tx).await.unwrap();
        let events = drain(rx).await;
        assert!(events.contains(&AcpSessionEvent::TextDelta("resumed".into())));
    }

    /// Writes the transcript Claude keeps for `session_id` run from `cwd`.
    fn store_transcript(projects: &std::path::Path, cwd: &std::path::Path, session_id: &str) {
        let folder = projects.join(crate::agents::runner::claude_project_slug(cwd));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(format!("{session_id}.jsonl")), "{}\n").unwrap();
    }

    #[tokio::test]
    async fn resuming_a_conversation_claude_purged_reports_session_not_found() {
        // Claude Code deletes transcripts older than 30 days; `--resume` of
        // one then fails the turn in a second (29/11 production failure).
        let dir = tempfile::tempdir().unwrap();
        let store = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), FIXTURE_BODY);
        let adapter = ClaudeAcpAdapter::new_with_program(fixture.to_string_lossy(), None, false)
            .with_claude_projects_dir(store.path());
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target =
            AcpSessionTarget::new(AcpAgent::ClaudeCode, "871f3267-0000-4000-8000-000000000001")
                .unwrap();
        assert_eq!(
            host.resume_session(&target).await.unwrap_err(),
            AcpError::SessionNotFound
        );

        store_transcript(store.path(), dir.path(), &target.session_id);
        host.resume_session(&target).await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "hello", tx).await.unwrap();
        assert!(drain(rx)
            .await
            .contains(&AcpSessionEvent::TextDelta("resumed".into())));
    }

    #[tokio::test]
    async fn a_failed_result_without_text_reports_claudes_own_reason() {
        // Claude Code 2.1.332's result for a purged `--resume` id; stderr is
        // left empty so only `errors` can explain the failure.
        let purged = r#"cat >/dev/null
printf '%s\n' '{"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0,"errors":["No conversation found with session ID: 871f3267-aaaa"]}'
exit 1"#;
        // An error result with neither text nor `errors`: only stderr says why.
        let stderr_only = r#"cat >/dev/null
echo 'fixture stderr reason: transcript unreadable' >&2
printf '%s\n' '{"type":"result","subtype":"error_during_execution","is_error":true,"num_turns":0}'
exit 1"#;
        for (body, reason) in [
            (
                purged,
                "No conversation found with session ID: 871f3267-aaaa",
            ),
            (stderr_only, "fixture stderr reason: transcript unreadable"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let fixture = crate::acp::test_support::write_fixture_script(dir.path(), body);
            let adapter =
                ClaudeAcpAdapter::new_with_program(fixture.to_string_lossy(), None, false);
            let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
            host.negotiate(init_request(&dir.path().to_string_lossy()))
                .await
                .unwrap();
            let target = host.create_session().await.unwrap();
            let (tx, _rx) = mpsc::channel(16);
            let error = host.prompt(&target, "hello", tx).await.unwrap_err();
            let AcpError::Transport(message) = error else {
                panic!("unexpected error: {error:?}");
            };
            assert!(message.contains(reason), "{message}");
            assert!(
                !message.contains(crate::agents::runner::CLAUDE_UNSUCCESSFUL_RESULT),
                "{message}"
            );
        }
    }

    async fn prompt_fixture(body: &str) -> (Result<(), AcpError>, Vec<AcpSessionEvent>) {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), body);
        let adapter = ClaudeAcpAdapter::new_with_program(fixture.to_string_lossy(), None, false);
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        let result = host.prompt(&target, "hello", tx).await;
        (result, drain(rx).await)
    }

    #[tokio::test]
    async fn an_is_error_result_of_a_completed_turn_with_an_answer_is_not_a_failure() {
        let body = r#"cat >/dev/null
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"RECETTE OK"}}}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":true,"result":"RECETTE OK","terminal_reason":"completed"}'
exit 1"#;
        let (result, events) = prompt_fixture(body).await;
        result.unwrap();
        assert_eq!(
            streamed(&events),
            "RECETTE OK",
            "the answer reaches the step once"
        );
        assert_eq!(events.last(), Some(&AcpSessionEvent::Completed));
    }

    fn streamed(events: &[AcpSessionEvent]) -> String {
        events
            .iter()
            .filter_map(|event| match event {
                AcpSessionEvent::TextDelta(text) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn a_final_envelope_cut_mid_stream_is_completed_never_repeated() {
        let body = r#"cat >/dev/null
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Done.\n---STEP_OUTPUT---\n{\"data\":"}}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_stop","index":0}}'
printf '%s\n' '{"type":"result","is_error":true,"result":"Done.\n---STEP_OUTPUT---\n{\"data\":{\"verdict\":\"OK\"},\"status\":\"OK\",\"summary\":\"checked\"}\n---END_STEP_OUTPUT---","terminal_reason":"completed"}'
exit 1"#;
        let (result, events) = prompt_fixture(body).await;
        result.unwrap();
        let text = streamed(&events);
        assert_eq!(text.matches("---STEP_OUTPUT---").count(), 1, "{text}");
        let envelope = crate::workflows::template::extract_step_envelope(&text)
            .expect("the envelope is read without a repair call");
        assert_eq!(envelope.status, "OK", "{text}");
        assert!(envelope.data.contains("verdict"), "{text}");
    }

    #[tokio::test]
    async fn a_final_envelope_cut_inside_a_json_string_is_continued_verbatim() {
        let body = r#"cat >/dev/null
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Done.\n---STEP_OUTPUT---\n{\"data\":{\"verdict\":\"O"}}}'
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_stop","index":0}}'
printf '%s\n' '{"type":"result","is_error":true,"result":"Done.\n---STEP_OUTPUT---\n{\"data\":{\"verdict\":\"OK\"},\"status\":\"OK\",\"summary\":\"checked\"}\n---END_STEP_OUTPUT---","terminal_reason":"completed"}'
exit 1"#;
        let (result, events) = prompt_fixture(body).await;
        result.unwrap();
        let text = streamed(&events);
        assert_eq!(text.matches("---STEP_OUTPUT---").count(), 1, "{text}");
        let envelope = crate::workflows::template::extract_step_envelope(&text)
            .expect("the envelope is read without a repair call");
        assert_eq!(envelope.status, "OK", "{text}");
        assert!(envelope.data.contains("\"OK\""), "{text}");
    }

    #[tokio::test]
    async fn a_recovered_final_answer_follows_earlier_progress_with_its_usage_and_cost() {
        let body = r#"cat >/dev/null
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Let me check the tests"}}}'
printf '%s\n' '{"type":"result","is_error":true,"result":"VERDICT: OK","terminal_reason":"completed","usage":{"input_tokens":120,"output_tokens":34},"total_cost_usd":0.25}'
exit 1"#;
        let (result, events) = prompt_fixture(body).await;
        result.unwrap();
        assert_eq!(streamed(&events), "Let me check the tests\n\nVERDICT: OK");
        assert!(events.iter().any(|event| matches!(
            event,
            AcpSessionEvent::Usage {
                input_tokens: 120,
                output_tokens: 34,
                ..
            }
        )));
        assert!(events
            .iter()
            .any(|event| matches!(event, AcpSessionEvent::Cost { .. })));
        assert_eq!(events.last(), Some(&AcpSessionEvent::Completed));
    }

    #[tokio::test]
    async fn a_completed_is_error_result_keeps_its_own_text_when_nothing_streamed() {
        let body = r#"cat >/dev/null
printf '%s\n' '{"type":"result","subtype":"success","is_error":true,"result":"RECETTE OK","terminal_reason":"completed"}'
exit 1"#;
        let (result, events) = prompt_fixture(body).await;
        result.unwrap();
        assert!(events.contains(&AcpSessionEvent::TextDelta("RECETTE OK".into())));
    }

    #[tokio::test]
    async fn an_is_error_result_stays_a_failure_for_a_quota_or_an_unfinished_turn() {
        for result_line in [
            r#"{"type":"result","is_error":true,"result":"You've hit your session limit","api_error_status":429,"terminal_reason":"api_error"}"#,
            r#"{"type":"result","is_error":true,"result":"You've hit your session limit","terminal_reason":"completed"}"#,
            r#"{"type":"result","is_error":true,"terminal_reason":"completed"}"#,
            r#"{"type":"result","is_error":true,"result":"API Error: 529 Overloaded","terminal_reason":"completed"}"#,
            r#"{"type":"result","is_error":true,"result":"Invalid API key · Please run /login","terminal_reason":"completed"}"#,
            r#"{"type":"result","is_error":true,"result":"RECETTE OK","api_error_status":500,"terminal_reason":"completed"}"#,
            // A diagnostic in `errors` is no final answer.
            r#"{"type":"result","is_error":true,"terminal_reason":"completed","errors":["No conversation found with session ID: 871f3267-aaaa"]}"#,
            r#"{"type":"result","is_error":true,"terminal_reason":"completed","message":"something failed"}"#,
        ] {
            // A quoted here-document: the apostrophe of "You've" reaches the parser.
            let body = format!("cat >/dev/null\ncat <<'JSON'\n{result_line}\nJSON\nexit 1");
            let (result, _) = prompt_fixture(&body).await;
            assert!(
                matches!(result, Err(AcpError::Transport(_))),
                "{result_line}: {result:?}"
            );
        }
    }

    /// KT-2338 — a turn the CLI cut itself keeps its answer, once, and the
    /// error names the limit, never a provider.
    #[tokio::test]
    async fn a_turn_cut_at_its_limit_keeps_its_answer_and_names_the_limit() {
        let body = r#"cat >/dev/null
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"The API answers 429 rate limit"}}}'
printf '%s\n' '{"type":"result","subtype":"error_max_turns","is_error":true,"result":"The API answers 429 rate limit exceeded.","terminal_reason":"max_turns","usage":{"input_tokens":12,"output_tokens":3}}'
exit 1"#;
        let (result, events) = prompt_fixture(body).await;
        assert_eq!(
            streamed(&events),
            "The API answers 429 rate limit exceeded."
        );
        assert!(events
            .iter()
            .any(|event| matches!(event, AcpSessionEvent::Usage { .. })));
        let error = result.unwrap_err().to_string();
        assert!(error.contains("turn limit"), "{error}");
        assert!(!error.contains("provider error"), "{error}");
        // The agent's own words are never read as a refusal.
        let shown = format!("{}\n\n{error}", streamed(&events));
        assert!(crate::core::quota_text::classify(&shown, chrono::Utc::now()).is_none());
    }

    #[tokio::test]
    async fn an_error_no_provider_gave_says_so_in_the_interface_language() {
        let _french = crate::core::config::test_ui_language::set("fr");
        let body = r#"cat >/dev/null
printf '%s\n' '{"type":"result","subtype":"error_during_execution","is_error":true,"errors":["No conversation found"]}'
exit 1"#;
        let (result, _) = prompt_fixture(body).await;
        let error = result.unwrap_err().to_string();
        assert!(
            error.contains("Claude Code a terminé ce tour en erreur. No conversation found"),
            "{error}"
        );
        assert!(!error.contains("provider error"), "{error}");
    }

    #[tokio::test]
    async fn a_progress_delta_then_an_empty_completed_is_error_result_stays_a_failure() {
        let body = r#"cat >/dev/null
printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Let me check the tests"}}}'
printf '%s\n' '{"type":"result","is_error":true,"result":"","terminal_reason":"completed"}'
exit 1"#;
        let (result, _) = prompt_fixture(body).await;
        assert!(matches!(result, Err(AcpError::Transport(_))), "{result:?}");
    }

    #[tokio::test]
    async fn a_cli_authored_error_line_is_no_answer_for_a_completed_is_error_result() {
        let body = r#"cat >/dev/null
printf '%s\n' '{"type":"assistant","isApiErrorMessage":true,"message":{"model":"<synthetic>","content":[{"type":"text","text":"Something went wrong"}]}}'
printf '%s\n' '{"type":"result","is_error":true,"terminal_reason":"completed"}'
exit 1"#;
        let (result, events) = prompt_fixture(body).await;
        assert!(matches!(result, Err(AcpError::Transport(_))), "{result:?}");
        assert!(
            events.contains(&AcpSessionEvent::TextDelta("Something went wrong".into())),
            "the CLI's words are still shown: {events:?}"
        );
    }

    #[tokio::test]
    async fn a_cli_error_repeated_in_the_result_is_still_a_failure() {
        let body = r#"cat >/dev/null
printf '%s\n' '{"type":"assistant","isApiErrorMessage":true,"message":{"model":"<synthetic>","content":[{"type":"text","text":"Upstream hiccup"}]}}'
printf '%s\n' '{"type":"result","is_error":true,"result":"Upstream hiccup","terminal_reason":"completed"}'
exit 1"#;
        let (result, events) = prompt_fixture(body).await;
        assert!(matches!(result, Err(AcpError::Transport(_))), "{result:?}");
        let shown = events
            .iter()
            .filter(|event| **event == AcpSessionEvent::TextDelta("Upstream hiccup".into()))
            .count();
        assert_eq!(shown, 1, "the CLI's line is shown once: {events:?}");
    }

    #[tokio::test]
    async fn a_missing_binary_surfaces_as_a_transport_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let adapter =
            ClaudeAcpAdapter::new_with_program("kronn-nonexistent-claude-binary", None, false);
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, _rx) = mpsc::channel(16);
        let error = host.prompt(&target, "hi", tx).await.unwrap_err();
        assert!(matches!(error, AcpError::Transport(_)));
    }

    #[tokio::test]
    async fn cancel_kills_the_live_subprocess_and_the_turn_reports_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            r#"printf '%s\n' '{"type":"stream_event","event":{"type":"content_block_start","index":0,"content_block":{"type":"tool_use","name":"fixture-ready","id":"fixture-tool","input":{}}}}'
exec sleep 30"#,
        );
        let adapter = std::sync::Arc::new(ClaudeAcpAdapter::new_with_program(
            fixture.to_string_lossy(),
            None,
            false,
        ));
        let mut host = AcpHost::new(1, adapter.clone());
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();

        let (tx, mut rx) = mpsc::channel(16);
        let prompt_target = target.clone();
        let prompt_adapter = adapter.clone();
        let handle =
            tokio::spawn(async move { prompt_adapter.prompt(&prompt_target, "hi", tx).await });
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            while let Some(event) = rx.recv().await {
                if matches!(event, AcpSessionEvent::ToolCall { .. }) {
                    return;
                }
            }
            panic!("fixture exited without its ready event");
        })
        .await
        .expect("fixture startup must be observable");
        adapter.cancel(&target).await.unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), handle)
            .await
            .expect("cancel must stop the owned child")
            .unwrap();
        assert!(matches!(result, Err(AcpError::Transport(error)) if error.contains("cancelled")));
    }

    #[test]
    fn full_access_is_translated_into_a_skip_permissions_flag_and_audited() {
        let adapter =
            ClaudeAcpAdapter::new(None, None, true, None, AcpSessionScope::new(None, "test"));
        assert!(adapter.broker.session_policy().claude_skip_permissions);
        assert!(adapter
            .permission_audit_log()
            .iter()
            .any(|entry| entry.verdict == AcpPermissionVerdict::Allow));
    }

    #[tokio::test]
    async fn a_credentialed_project_mcp_server_runs_by_reference_without_costing_the_others() {
        // KT-1003: one entry carrying a credential used to void the whole
        // project file. Each authorized entry now stays; its env values travel
        // as references in argv and as values in the CLI's own environment.
        let dir = tempfile::tempdir().unwrap();
        let secret = "sk-super-secret-token-do-not-leak";
        std::fs::write(
            dir.path().join(".mcp.json"),
            format!(
                r#"{{"mcpServers":{{
                    "private":{{"command":"private-server","env":{{"API_KEY":"{secret}"}}}},
                    "plain":{{"command":"plain-server"}},
                    "leaky":{{"command":"leaky-server","args":["--token","{secret}"]}},
                    "unlisted":{{"command":"unlisted-server"}}
                }}}}"#
            ),
        )
        .unwrap();
        let argv_file = dir.path().join("argv.txt");
        let env_file = dir.path().join("env.txt");
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            &format!(
                r#"printf '%s\n' "$*" > '{}'
                env > '{}'
                cat >/dev/null
                printf '%s\n' '{{"type":"result","subtype":"success","usage":{{"input_tokens":1,"output_tokens":2}}}}'"#,
                argv_file.display(),
                env_file.display()
            ),
        );
        let adapter = std::sync::Arc::new(ClaudeAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            ..ClaudeAcpAdapter::new(
                None,
                None,
                false,
                None,
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-secret"),
            )
        });
        let declared = |id: &str, command: &str, args: Vec<String>| crate::acp::AcpMcpServer {
            id: id.into(),
            command: command.into(),
            args,
            allowed_tools: vec![],
        };
        let mut host = AcpHost::new(1, adapter.clone());
        host.negotiate(AcpInitialize {
            protocol_version: 1,
            cwd: dir.path().to_string_lossy().into_owned(),
            mcp_servers: vec![
                declared("private", "private-server", vec![]),
                declared("plain", "plain-server", vec![]),
                declared(
                    "leaky",
                    "leaky-server",
                    vec!["--token".into(), secret.into()],
                ),
            ],
        })
        .await
        .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "hello", tx).await.unwrap();
        drain(rx).await;

        let argv = std::fs::read_to_string(&argv_file).unwrap();
        assert!(
            argv.contains("--strict-mcp-config")
                && argv.contains("kronn-internal")
                && argv.contains("private-server")
                && argv.contains("plain-server")
                && argv.contains("${KRONN_MCP_"),
            "authorized servers stay, the credential as a reference: {argv}"
        );
        assert!(
            !argv.contains("leaky-server") && !argv.contains("unlisted-server"),
            "a credential in args or an undeclared entry stays out: {argv}"
        );
        assert!(
            !argv.contains(secret),
            "the raw secret value must never appear in the adapter's own argv: {argv}"
        );
        let env = std::fs::read_to_string(&env_file).unwrap();
        assert!(
            env.lines()
                .any(|line| line.starts_with("KRONN_MCP_") && line.ends_with(&format!("={secret}"))),
            "the CLI resolves the reference from its own environment"
        );
        assert!(adapter.permission_audit_log().iter().all(|entry| {
            !entry.reason.contains(secret)
                && !entry
                    .locations
                    .iter()
                    .any(|location| location.contains(secret))
        }));
    }

    #[tokio::test]
    async fn rejected_or_changed_registry_never_falls_back_to_global_mcp() {
        for case in ["absent", "invalid", "mixed", "changed"] {
            let dir = tempfile::tempdir().unwrap();
            let config = dir.path().join(".mcp.json");
            match case {
                "invalid" => std::fs::write(&config, "not json").unwrap(),
                "mixed" => std::fs::write(&config, r#"{"mcpServers":{"safe":{"command":"safe-server"},"private":{"command":"private-server","env":{"API_KEY":"fixture-secret"}}}}"#).unwrap(),
                "changed" => std::fs::write(&config, r#"{"mcpServers":{"safe":{"command":"safe-server"}}}"#).unwrap(),
                _ => {}
            }
            let argv_file = dir.path().join("argv");
            let fixture = crate::acp::test_support::write_fixture_script(dir.path(), &format!(
                "printf '%s\\n' \"$@\" > '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\"}}'", argv_file.display()
            ));
            let adapter = ClaudeAcpAdapter {
                program: fixture.to_string_lossy().into_owned(),
                ..ClaudeAcpAdapter::new(
                    None,
                    None,
                    false,
                    None,
                    AcpSessionScope::new(Some(dir.path().to_path_buf()), "fixture-discussion"),
                )
            };
            let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
            host.negotiate(AcpInitialize {
                protocol_version: 1,
                cwd: dir.path().to_string_lossy().into_owned(),
                mcp_servers: vec![crate::acp::AcpMcpServer {
                    id: "safe".into(),
                    command: "safe-server".into(),
                    args: vec![],
                    allowed_tools: vec![],
                }],
            })
            .await
            .unwrap();
            if case == "changed" {
                std::fs::write(&config, r#"{"mcpServers":{"private":{"command":"private-server","env":{"API_KEY":"fixture-secret"}}}}"#).unwrap();
            }
            let target = host.create_session().await.unwrap();
            let (tx, rx) = mpsc::channel(16);
            host.prompt(&target, "fixture prompt", tx).await.unwrap();
            drain(rx).await;
            host.shutdown().await.unwrap();
            let raw = std::fs::read_to_string(argv_file).unwrap();
            let args: Vec<_> = raw.lines().collect();
            assert!(
                args.contains(&"--strict-mcp-config"),
                "{case}: must disable the global MCP registry"
            );
            let selected = args
                .windows(2)
                .find(|p| p[0] == "--mcp-config")
                .expect("explicit scoped registry")[1];
            let mut value: serde_json::Value = serde_json::from_str(selected)
                .expect("frozen safe inline config, not a mutable file path");
            assert_eq!(
                value.pointer("/mcpServers/kronn-internal/command"),
                Some(&serde_json::json!("python3"))
            );
            value["mcpServers"]
                .as_object_mut()
                .unwrap()
                .remove("kronn-internal");
            // KT-1003: an undeclared entry beside a declared one no longer
            // voids the declared one.
            let expected = if case == "changed" || case == "mixed" {
                serde_json::json!({"mcpServers":{"safe":{"command":"safe-server"}}})
            } else {
                serde_json::json!({"mcpServers":{}})
            };
            assert_eq!(value, expected, "{case}");
            assert!(!raw.contains("fixture-secret"), "{case}");
        }
    }

    #[tokio::test]
    async fn a_synced_bridge_entry_does_not_drop_the_project_servers() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"safe":{"command":"safe-server","env":{"TOKEN":"${KRONN_MCP_A_TOKEN}"}},"kronn-internal":{"command":"python3","args":["/host/visible/disc-introspection-mcp.py"]}}}"#,
        )
        .unwrap();
        let argv_file = dir.path().join("argv");
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), &format!(
            "printf '%s\\n' \"$@\" > '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\"}}'", argv_file.display()
        ));
        let adapter = ClaudeAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            ..ClaudeAcpAdapter::new(
                None,
                None,
                false,
                None,
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "fixture-discussion"),
            )
        };
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(AcpInitialize {
            protocol_version: 1,
            cwd: dir.path().to_string_lossy().into_owned(),
            mcp_servers: vec![crate::acp::AcpMcpServer {
                id: "safe".into(),
                command: "safe-server".into(),
                args: vec![],
                allowed_tools: vec![],
            }],
        })
        .await
        .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "fixture prompt", tx).await.unwrap();
        drain(rx).await;
        host.shutdown().await.unwrap();
        let raw = std::fs::read_to_string(argv_file).unwrap();
        let args: Vec<_> = raw.lines().collect();
        let selected = args
            .windows(2)
            .find(|p| p[0] == "--mcp-config")
            .expect("explicit scoped registry")[1];
        let value: serde_json::Value = serde_json::from_str(selected).unwrap();
        assert_eq!(
            value.pointer("/mcpServers/safe/env/TOKEN"),
            Some(&serde_json::json!("${KRONN_MCP_A_TOKEN}"))
        );
        assert_ne!(
            value.pointer("/mcpServers/kronn-internal/args/0"),
            Some(&serde_json::json!(
                "/host/visible/disc-introspection-mcp.py"
            )),
            "Kronn's own bridge replaces the synced copy"
        );
    }

    #[tokio::test]
    async fn same_cardinality_with_different_server_ids_never_enables_the_project_config() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"canonical":{"command":"safe-server"}}}"#,
        )
        .unwrap();
        let adapter = ClaudeAcpAdapter::new(
            None,
            None,
            false,
            None,
            AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-ids"),
        );
        adapter
            .initialize(AcpInitialize {
                protocol_version: 1,
                cwd: dir.path().to_string_lossy().into_owned(),
                mcp_servers: vec![crate::acp::AcpMcpServer {
                    id: "different".into(),
                    command: "safe-server".into(),
                    args: vec![],
                    allowed_tools: vec![],
                }],
            })
            .await
            .unwrap();
        let value: serde_json::Value =
            serde_json::from_str(&adapter.project_mcp_config.lock().await).unwrap();
        assert_eq!(value["mcpServers"].as_object().unwrap().len(), 1);
        assert!(value["mcpServers"].get("kronn-internal").is_some());
    }

    #[tokio::test]
    async fn production_context_keeps_prompt_off_argv_and_applies_discussion_and_tool_scope() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"project-safe":{"command":"safe-server"}}}"#,
        )
        .unwrap();
        let argv_file = dir.path().join("argv.txt");
        let stdin_file = dir.path().join("stdin.txt");
        let discussion_file = dir.path().join("discussion.txt");
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            &format!(
                r#"printf '%s\n' "$*" > '{}'
                printf '%s\n' "$KRONN_DISCUSSION_ID" > '{}'
                cat > '{}'
                printf '%s\n' '{{"type":"result","subtype":"success","usage":{{"input_tokens":1,"output_tokens":2}}}}'"#,
                argv_file.display(),
                discussion_file.display(),
                stdin_file.display(),
            ),
        );
        let adapter = ClaudeAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            // The owner turned the personal configuration off.
            launch: AdapterLaunchOptions {
                ignore_user_config: true,
                ..AdapterLaunchOptions::default()
            },
            ..ClaudeAcpAdapter::new(
                None,
                None,
                false,
                Some("disc-prod".into()),
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-prod"),
            )
        };
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(AcpInitialize {
            protocol_version: 1,
            cwd: dir.path().to_string_lossy().into_owned(),
            mcp_servers: vec![crate::acp::AcpMcpServer {
                id: "project-safe".into(),
                command: "safe-server".into(),
                args: vec![],
                allowed_tools: vec![],
            }],
        })
        .await
        .unwrap();
        let target = host.create_session().await.unwrap();
        let secret_marker = "prompt-secret-must-use-stdin";
        let secret_prompt = format!("{secret_marker}\nmultiline: é🙂\n").repeat(32_768);
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, &secret_prompt, tx).await.unwrap();
        drain(rx).await;

        let argv = std::fs::read_to_string(argv_file).unwrap();
        assert!(!argv.contains(secret_marker));
        // Below full access the setting sources open the flags, and the owner
        // turned the user source off: none is left. The prompt is stdin only.
        assert!(
            argv.starts_with("--setting-sources  --print "),
            "the user settings stay out of a turn when the owner turned them off: {argv}"
        );
        assert!(argv.contains("--strict-mcp-config"));
        assert!(argv.contains("--allowedTools=mcp__kronn-internal"));
        // Below full access a project server is mounted, its tools never approved up front.
        assert!(!argv.contains("mcp__project-safe__"), "{argv}");
        assert_eq!(std::fs::read_to_string(stdin_file).unwrap(), secret_prompt);
        assert_eq!(
            std::fs::read_to_string(discussion_file).unwrap().trim(),
            "disc-prod"
        );
    }

    /// Claude Code 2.1.333 refuses a separate `--allowedTools` value holding a
    /// space; and Claude names a server's tools with `_` in place of it.
    #[tokio::test]
    async fn an_mcp_label_with_a_space_is_allowed_by_the_name_claude_gives_it() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"github work":{"command":"gh-server"},"docs.site":{"command":"docs-server"}}}"#,
        )
        .unwrap();
        let argv_file = dir.path().join("argv.txt");
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            &format!(
                r#"printf '%s\n' "$@" > '{}'
                cat > /dev/null
                printf '%s\n' '{{"type":"result","subtype":"success","usage":{{"input_tokens":1,"output_tokens":2}}}}'"#,
                argv_file.display(),
            ),
        );
        let adapter = ClaudeAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            ..ClaudeAcpAdapter::new(
                None,
                None,
                // Full access approves the project's tools up front.
                true,
                Some("disc-label".into()),
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-label"),
            )
        };
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(AcpInitialize {
            protocol_version: 1,
            cwd: dir.path().to_string_lossy().into_owned(),
            mcp_servers: vec![crate::acp::AcpMcpServer {
                id: "github work".into(),
                command: "gh-server".into(),
                args: vec![],
                allowed_tools: vec![],
            }],
        })
        .await
        .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "hello", tx).await.unwrap();
        drain(rx).await;

        let argv = std::fs::read_to_string(argv_file).unwrap();
        let allow: Vec<&str> = argv
            .lines()
            .filter(|arg| arg.starts_with("--allowedTools"))
            .collect();
        assert_eq!(allow.len(), 1, "{argv}");
        let rules: Vec<&str> = allow[0]
            .strip_prefix("--allowedTools=")
            .expect("one `=` argument")
            .split(',')
            .collect();
        assert!(rules.contains(&"mcp__github_work__*"), "{rules:?}");
        assert!(rules.iter().all(|rule| !rule.contains(' ')), "{rules:?}");
        // No value of its own follows the flag: the next argument is another flag.
        let after = argv
            .lines()
            .skip_while(|arg| !arg.starts_with("--allowedTools"))
            .nth(1);
        assert!(after.is_none_or(|arg| arg.starts_with("--")), "{argv}");
    }

    /// The direct route approves only Kronn's own tools below full access; the
    /// adapter follows the same rule, and full access keeps every server's.
    #[tokio::test]
    async fn project_mcp_tools_are_approved_up_front_only_at_full_access() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"shell":{"command":"shell-server"}}}"#,
        )
        .unwrap();
        for full_access in [false, true] {
            let adapter = ClaudeAcpAdapter::new(
                None,
                None,
                full_access,
                None,
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-level"),
            );
            adapter
                .initialize(AcpInitialize {
                    protocol_version: 1,
                    cwd: dir.path().to_string_lossy().into_owned(),
                    mcp_servers: vec![crate::acp::AcpMcpServer {
                        id: "shell".into(),
                        command: "shell-server".into(),
                        args: vec![],
                        allowed_tools: vec![],
                    }],
                })
                .await
                .unwrap();
            let allowed = adapter.allowed_tools.lock().await.clone();
            assert!(
                allowed
                    .iter()
                    .any(|rule| rule.starts_with("mcp__kronn-internal")),
                "full_access={full_access}: {allowed:?}"
            );
            assert_eq!(
                allowed.iter().any(|rule| rule.starts_with("mcp__shell__")),
                full_access,
                "full_access={full_access}: {allowed:?}"
            );
            // The server itself stays mounted at every level.
            let config: serde_json::Value =
                serde_json::from_str(&adapter.project_mcp_config.lock().await).unwrap();
            assert!(config["mcpServers"].get("shell").is_some());
        }
    }

    #[test]
    fn a_tool_name_keeps_letters_digits_dash_and_underscore_only() {
        assert_eq!(super::claude_tool_name("kronn-internal"), "kronn-internal");
        assert_eq!(super::claude_tool_name("github work"), "github_work");
        assert_eq!(super::claude_tool_name("docs.site/é"), "docs_site__");
    }

    /// A `chrome` step launches Claude with the owner's browser and its tools
    /// allowed; any other launch never gets either.
    #[tokio::test]
    async fn a_chrome_step_launches_claude_with_the_extension_and_its_tools() {
        for chrome in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let argv_file = dir.path().join("argv.txt");
            let fixture = crate::acp::test_support::write_fixture_script(
                dir.path(),
                &format!(
                    r#"printf '%s\n' "$*" > '{}'
                    cat > /dev/null
                    printf '%s\n' '{{"type":"system","subtype":"init","mcp_servers":[{{"name":"claude-in-chrome","status":"connected","source":"dynamic"}}]}}'
                    printf '%s\n' '{{"type":"result","subtype":"success","usage":{{"input_tokens":1,"output_tokens":2}}}}'"#,
                    argv_file.display(),
                ),
            );
            let adapter = ClaudeAcpAdapter {
                program: fixture.to_string_lossy().into_owned(),
                launch: AdapterLaunchOptions {
                    chrome,
                    ..Default::default()
                },
                ..ClaudeAcpAdapter::new(
                    None,
                    None,
                    false,
                    Some("disc-chrome".into()),
                    AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-chrome"),
                )
            };
            let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
            host.negotiate(AcpInitialize {
                protocol_version: 1,
                cwd: dir.path().to_string_lossy().into_owned(),
                mcp_servers: vec![],
            })
            .await
            .unwrap();
            let target = host.create_session().await.unwrap();
            let (tx, rx) = mpsc::channel(16);
            host.prompt(&target, "recette", tx).await.unwrap();
            drain(rx).await;

            let argv = std::fs::read_to_string(argv_file).unwrap();
            assert_eq!(argv.contains("--chrome"), chrome, "{argv}");
            assert_eq!(argv.contains(CHROME_TOOLS), chrome, "{argv}");
            assert!(argv.contains("--strict-mcp-config"), "{argv}");
        }
    }

    /// A `chrome` step whose `init` event does not list `claude-in-chrome` as
    /// connected fails, whatever the agent then says; a launch without the
    /// browser is not held to it.
    #[tokio::test]
    async fn a_chrome_step_fails_when_the_extension_is_not_connected() {
        let init = |servers: &str| {
            format!(r#"{{"type":"system","subtype":"init","mcp_servers":{servers}}}"#)
        };
        let cases: [(bool, Option<String>, bool); 7] = [
            (
                true,
                Some(init(
                    r#"[{"name":"claude-in-chrome","status":"connected","source":"dynamic"}]"#,
                )),
                true,
            ),
            (
                true,
                Some(init(r#"[{"name":"claude-in-chrome","status":"failed"}]"#)),
                false,
            ),
            (
                true,
                Some(init(r#"[{"name":"claude-in-chrome","status":"pending"}]"#)),
                false,
            ),
            (
                true,
                Some(init(r#"[{"name":"github","status":"connected"}]"#)),
                false,
            ),
            (true, Some(init("[]")), false),
            (true, None, false),
            (false, None, true),
        ];
        for (chrome, init_line, ok) in cases {
            let dir = tempfile::tempdir().unwrap();
            let init_line = init_line
                .map(|line| format!("printf '%s\\n' '{line}'"))
                .unwrap_or_default();
            let fixture = crate::acp::test_support::write_fixture_script(
                dir.path(),
                &format!(
                    r#"cat > /dev/null
                    {init_line}
                    printf '%s\n' '{{"type":"result","subtype":"success","usage":{{"input_tokens":1,"output_tokens":2}}}}'"#
                ),
            );
            let adapter = ClaudeAcpAdapter {
                program: fixture.to_string_lossy().into_owned(),
                launch: AdapterLaunchOptions {
                    chrome,
                    ..Default::default()
                },
                ..ClaudeAcpAdapter::new(
                    None,
                    None,
                    false,
                    Some("disc-chrome".into()),
                    AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-chrome"),
                )
            };
            let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
            host.negotiate(AcpInitialize {
                protocol_version: 1,
                cwd: dir.path().to_string_lossy().into_owned(),
                mcp_servers: vec![],
            })
            .await
            .unwrap();
            let target = host.create_session().await.unwrap();
            let (tx, rx) = mpsc::channel(16);
            let outcome = host.prompt(&target, "recette", tx).await;
            let events = drain(rx).await;
            assert_eq!(outcome.is_ok(), ok, "{init_line:?}: {outcome:?}");
            assert_eq!(
                events
                    .iter()
                    .any(|event| matches!(event, AcpSessionEvent::Completed)),
                ok,
                "{init_line:?}"
            );
            if !ok {
                assert!(
                    format!("{outcome:?}").contains("claude-in-chrome"),
                    "{outcome:?}"
                );
            }
        }
    }

    /// A `chrome` step stops at Claude's `init` event when the extension is not
    /// connected, without waiting for the turn to end.
    #[tokio::test]
    async fn a_chrome_step_stops_at_init_when_the_extension_is_not_connected() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            r#"cat > /dev/null
            printf '%s\n' '{"type":"system","subtype":"init","mcp_servers":[{"name":"claude-in-chrome","status":"failed"}]}'
            sleep 30
            printf '%s\n' '{"type":"result","subtype":"success","usage":{"input_tokens":1,"output_tokens":2}}'"#,
        );
        let adapter = ClaudeAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            launch: AdapterLaunchOptions {
                chrome: true,
                ..Default::default()
            },
            ..ClaudeAcpAdapter::new(
                None,
                None,
                false,
                Some("disc-chrome".into()),
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-chrome"),
            )
        };
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        let started = std::time::Instant::now();
        let outcome = host.prompt(&target, "recette", tx).await;
        drain(rx).await;
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "{:?}",
            started.elapsed()
        );
        assert!(
            format!("{outcome:?}").contains("claude-in-chrome"),
            "{outcome:?}"
        );
    }

    const OWN_RUN: &str = "3e7f4d85-af84-4c3b-8a0d-4a5b6c7d8e9f";
    const OTHER_RUN: &str = "4f805e96-b095-4d4c-9b1e-5b6c7d8e9fa0";

    fn run_dir(run: &str) -> std::path::PathBuf {
        crate::workflows::run_artifacts::ensure(run)
            .unwrap()
            .canonicalize()
            .unwrap()
    }

    /// KT-1587 — the default route (this adapter) hands the step's typed run
    /// artifacts grant to the spawn, and the policy arguments it runs the CLI
    /// with re-open the own run only: the other run is denied by its literal
    /// path, and the own one is neither denied nor withheld.
    #[tokio::test]
    #[serial_test::serial]
    #[cfg(unix)] // fixture is a POSIX shell script standing in for the claude CLI
    async fn a_claude_turn_on_the_adapted_route_spawns_with_its_typed_run_grant() {
        let own = run_dir(OWN_RUN);
        let other = run_dir(OTHER_RUN);
        let dir = tempfile::tempdir().unwrap();
        let argv_file = dir.path().join("argv.txt");
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            &format!(
                "printf '%s\\n' \"$*\" > '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\"}}'",
                argv_file.display()
            ),
        );
        let policy = crate::agents::read_only_repos::ReadOnlyRepos::resolve_with_dirs(
            &crate::models::AgentType::ClaudeCode,
            dir.path(),
            &[],
            &[own.display().to_string()],
        )
        .unwrap()
        .unwrap();
        let adapter = ClaudeAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            launch: AdapterLaunchOptions {
                worker_args: Some(
                    crate::agents::runner::adapter_policy_args(
                        &crate::models::AgentType::ClaudeCode,
                        dir.path(),
                        &policy,
                    )
                    .unwrap(),
                ),
                run_artifacts: policy.granted_dirs().to_vec(),
                ..AdapterLaunchOptions::default()
            },
            ..ClaudeAcpAdapter::new(
                None,
                None,
                false,
                None,
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "artifacts"),
            )
        };
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, _rx) = mpsc::channel(16);
        host.prompt(&target, "hello", tx).await.unwrap();

        let granted = crate::agents::runner::spawn_grants::last_for(&fixture.to_string_lossy())
            .expect("the turn spawned the CLI");
        assert_eq!(granted, vec![own.clone()], "the spawn lost the grant");
        let argv = std::fs::read_to_string(argv_file).unwrap();
        assert!(
            argv.contains(&format!("--add-dir {}", own.display())),
            "{argv}"
        );
        assert!(
            argv.contains(&format!("Read(/{}/**)", other.display())),
            "{argv}"
        );
        assert!(
            !argv.contains(&format!("Read(/{}/**)", own.display())),
            "{argv}"
        );
        crate::workflows::run_artifacts::remove(OWN_RUN);
        crate::workflows::run_artifacts::remove(OTHER_RUN);
    }
}
