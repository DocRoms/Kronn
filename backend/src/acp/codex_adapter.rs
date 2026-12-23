//! Adapts Codex CLI's own non-interactive protocol to `AcpTransport`.
//!
//! Codex has no vendor ACP subcommand either (verified: `codex --help` on the
//! installed CLI, codex-cli 0.151.0, lists no `acp`/`--acp`; `codex app-server`
//! exists but is explicitly `[experimental]`, daemon/proxy-shaped rather than
//! a simple spawn-and-speak-stdio process, and not a "vendor-documented"
//! command in the sense `native_acp_command` requires — so this adapter drives
//! the stable, documented `codex exec` surface instead:
//! - `codex exec --json <prompt>` starts a new thread and streams `ThreadEvent`
//!   JSONL to stdout; the very first event is `{"type":"thread.started",
//!   "thread_id":"..."}` (verified against the upstream `codex-rs/exec/src/
//!   exec_events.rs` source, since no live API access was available to
//!   observe it directly).
//! - `codex exec resume <thread_id> --json <prompt>` continues that thread —
//!   but `--sandbox` is NOT accepted on `resume` (verified via `codex exec
//!   resume --help`, unlike the top-level `codex exec`), and a resumed turn
//!   does not keep the first turn's mode, so it gets `-c sandbox_mode=...`.
//!
//! Codex cannot hand out a session id before the first turn runs (unlike
//! Claude's `--session-id`), so `create_session` allocates Kronn's own
//! correlation id as the opaque `AcpSessionTarget`, and the real Codex
//! `thread_id` is tracked separately, exposed via `native_session_id` once
//! known so the caller can persist it for a cross-restart resume.
//!
//! `codex exec`/`codex exec resume` have no live permission callback either
//! (only static `--sandbox`/`--dangerously-bypass-approvals-and-sandbox`
//! flags), so — exactly like the Claude adapter — permission policy is
//! computed once per session by [`AcpPermissionBroker::session_policy`].
//! MCP is an explicit project-only override reconstructed by the scoped
//! broker, not the account's global multi-project registry. Credential-bearing
//! declarations are omitted. The trusted `kronn-internal` bridge forwards only
//! fixed environment variable names, never credential values in argv/prompt.
//! Task workers instead reuse the direct worker's narrower launch policy.

use super::adapter_process::{AdapterProcess, StderrTail};
use crate::agents::runner::{AdapterLaunchOptions, PromptCacheUsage, SpawnIo};
use async_trait::async_trait;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::{mpsc, Mutex};

use super::codex_session_watch::{self, SessionWatch};
use super::permission_broker::{AcpAuditEntry, AcpPermissionBroker, AcpSessionScope};
use super::{
    AcpAgent, AcpCapability, AcpConfigOption, AcpError, AcpInitialize, AcpMcpServer,
    AcpNegotiatedCapabilities, AcpSessionEvent, AcpSessionTarget, AcpTransport,
};

pub struct CodexAcpAdapter {
    program: String,
    cwd: Mutex<Option<PathBuf>>,
    model: Option<String>,
    reasoning_effort: Option<String>,
    broker: AcpPermissionBroker,
    /// The real Codex `thread_id`, once known. Seeded at construction to
    /// resume a thread from a previous Kronn process; otherwise populated
    /// from the first turn's `thread.started` event.
    thread_id: Mutex<Option<String>>,
    process: AdapterProcess,
    /// Forwarded to the subprocess as `KRONN_DISCUSSION_ID` so the
    /// kronn-internal MCP bridge knows which discussion to introspect
    /// (KT-542 review: this was previously dropped on the adapter path).
    discussion_id: Option<String>,
    launch: AdapterLaunchOptions,
    store: Option<crate::agents::runner::AcpSessionStore>,
    /// Where Codex keeps its session files, and how often the thread's is read.
    codex_home: Option<PathBuf>,
    session_poll: Duration,
    /// Whether this turn's session file was found (KT-2634).
    session_followed: Arc<AtomicBool>,
}

impl CodexAcpAdapter {
    /// Follows session files under `home`, read every `poll`.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn with_session_files(mut self, home: &std::path::Path, poll: Duration) -> Self {
        self.codex_home = Some(home.to_owned());
        self.session_poll = poll;
        self
    }

    /// Runs `program` instead of the vendor CLI.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn with_program(mut self, program: &std::path::Path) -> Self {
        self.program = program.to_string_lossy().into_owned();
        self.codex_home = None;
        self
    }

    pub fn new(
        model: Option<String>,
        reasoning_effort: Option<String>,
        full_access: bool,
        seed_native_thread_id: Option<String>,
        discussion_id: Option<String>,
        scope: AcpSessionScope,
    ) -> Self {
        Self {
            program: "codex".to_owned(),
            cwd: Mutex::new(None),
            model,
            reasoning_effort,
            broker: AcpPermissionBroker::scoped(full_access, scope),
            thread_id: Mutex::new(seed_native_thread_id),
            process: AdapterProcess::default(),
            discussion_id,
            launch: AdapterLaunchOptions::default(),
            store: None,
            codex_home: codex_session_watch::codex_home(),
            session_poll: codex_session_watch::POLL,
            session_followed: Arc::default(),
        }
    }

    pub(crate) fn with_discussion_store(
        mut self,
        store: Option<crate::agents::runner::AcpSessionStore>,
    ) -> Self {
        self.store = store;
        self
    }

    pub(crate) fn with_launch_options(mut self, launch: AdapterLaunchOptions) -> Self {
        self.launch = launch;
        self
    }

    /// Test-only: drive a fixture script instead of the real `codex` binary.
    #[cfg(any(test, feature = "test-support"))]
    fn new_with_program(
        program: impl Into<String>,
        model: Option<String>,
        full_access: bool,
        seed_native_thread_id: Option<String>,
    ) -> Self {
        Self {
            program: program.into(),
            codex_home: None,
            ..Self::new(
                model,
                None,
                full_access,
                seed_native_thread_id,
                None,
                AcpSessionScope::new(None, "test"),
            )
        }
    }

    pub fn permission_audit_log(&self) -> Vec<AcpAuditEntry> {
        self.broker.audit_log()
    }

    /// The arguments a turn opens with: its command, the owner's configuration
    /// switch, the thread it resumes.
    fn turn_args(&self, known_thread: Option<&String>) -> Vec<String> {
        let mut args: Vec<String> = self
            .launch
            .worker_args
            .clone()
            .unwrap_or_else(|| vec!["exec".into()]);
        if self.launch.ignore_user_config {
            crate::core::agent_user_config::apply_to_args(
                &crate::models::AgentType::Codex,
                &mut args,
            );
        }
        if let Some(thread) = known_thread {
            args.push("resume".into());
            args.push(thread.clone());
        }
        args
    }

    /// The sandbox mode a turn passes. `codex exec resume` rejects `--sandbox`
    /// and does not keep the first turn's mode, so a resumed turn passes it as a
    /// config override. Worker and read-only-repo launches carry their own.
    fn sandbox_args(&self, resumed: bool) -> Vec<String> {
        if self.launch.worker_context.is_some() || self.launch.worker_args.is_some() {
            return Vec::new();
        }
        match self.broker.session_policy().codex_sandbox {
            Some(sandbox) if resumed => vec!["-c".into(), format!("sandbox_mode=\"{sandbox}\"")],
            Some(sandbox) => vec![format!("--sandbox={sandbox}")],
            None => Vec::new(),
        }
    }

    fn spawn_launch<'a>(
        &'a self,
        args: &'a [String],
        registered: &'a Result<crate::core::vault_guard::OutsideRoom, String>,
    ) -> crate::agents::runner::ConfinedLaunch<'a> {
        crate::agents::runner::ConfinedLaunch {
            binary: &self.program,
            npx_package: None,
            args,
            npx: false,
            env_key: "OPENAI_API_KEY",
            full_access: self.broker.full_access(),
            task_worker: self.launch.worker_context.is_some(),
            run_artifacts: &self.launch.run_artifacts,
            codex_room: self.launch.codex_room.as_ref(),
            codex_registered: registered,
        }
    }

    fn registered(&self) -> Result<crate::core::vault_guard::OutsideRoom, String> {
        match &self.launch.codex_registered_unread {
            Some(why) => Err(why.clone()),
            None => Ok(self.launch.codex_registered_hidden.clone()),
        }
    }

    /// The sandbox refusal this adapter's next turn in `cwd` would meet at its
    /// spawn: checked before the session starts, so it is settled as a refusal.
    pub(crate) async fn launch_refusal(&self, cwd: &std::path::Path) -> Option<String> {
        let known = self.thread_id.lock().await.clone();
        let mut args = self.turn_args(known.as_ref());
        args.extend(self.sandbox_args(known.is_some()));
        args.push("-".into());
        let registered = self.registered();
        crate::agents::runner::spawn_refusal(self.spawn_launch(&args, &registered), cwd)
    }
}

/// Captured from the approved project launch, never from model text or
/// a tool's output. No command, arguments or secrets go into a question.
#[derive(Default)]
struct TurnPermissions {
    known: crate::db::discussion_mcp::Permissions,
    launches: std::collections::BTreeMap<String, String>,
}

impl TurnPermissions {
    fn overrides(&mut self, cwd: &Path, server: &AcpMcpServer) -> Option<String> {
        use base64::Engine as _;
        use sha2::{Digest, Sha256};
        let identity =
            serde_json::to_vec(&(cwd, &server.id, &server.command, &server.args)).ok()?;
        let fingerprint =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(identity));
        let tools = self
            .known
            .approved
            .iter()
            .filter(|t| {
                t.server == server.id && t.fingerprint == fingerprint && valid_tool(&t.tool)
            })
            .map(|t| format!(r#""{}"={{approval_mode="approve"}}"#, t.tool))
            .collect::<std::collections::BTreeSet<_>>();
        self.launches.insert(server.id.clone(), fingerprint);
        if tools.is_empty() {
            return None;
        }
        Some(format!(
            ",tools={{{}}}",
            tools.into_iter().collect::<Vec<_>>().join(",")
        ))
    }

    fn denied(&self, server: String, tool: String) -> Option<crate::db::discussion_mcp::Tool> {
        let fingerprint = self.launches.get(&server)?.clone();
        let request = crate::db::discussion_mcp::Tool {
            server,
            tool,
            fingerprint,
        };
        (!self.known.approved.contains(&request) && !self.known.pending.contains(&request))
            .then_some(request)
    }
}

fn valid_tool(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
}

fn approval_denied(event: &Value) -> Option<(String, String)> {
    let item = &event["item"];
    if event["type"] != "item.completed"
        || item["type"] != "mcp_tool_call"
        || item["status"] != "failed"
        || item.pointer("/error/message")?.as_str()?
            != "MCP tool call cancelled: interactive approval is unavailable in exec mode"
    {
        return None;
    }
    let server = item["server"].as_str()?;
    let tool = item["tool"].as_str()?;
    (valid_tool(server) && valid_tool(tool)).then(|| (server.to_owned(), tool.to_owned()))
}

/// Codex merges this table into its host config. Only grant tools for
/// project launches verified by the broker. For a matching host sync, use
/// Codex's key and leave all launch settings (including secrets) on the host.
/// A missing bridge fails the launch closed.
fn codex_project_mcp_override(
    cwd: &Path,
    broker: &AcpPermissionBroker,
    step_tools: Option<&crate::models::StepTools>,
    permissions: &mut TurnPermissions,
) -> Option<String> {
    // KT-908 — a step that declared its tools gets only Kronn's bridge,
    // narrowed to them, or no server at all.
    if let Some(tools) = step_tools {
        if tools.kronn_internal.is_empty() || broker.audit_excludes("kronn-internal") {
            return Some("mcp_servers={}".into());
        }
        let mut launch = crate::agents::runner::disc_introspection_mcp_command()?;
        launch
            .args
            .push(crate::agents::runner::step_tools_bridge_arg(tools));
        broker.register_trusted_mcp_server(&AcpMcpServer {
            id: "kronn-internal".to_owned(),
            command: launch.command.clone(),
            args: launch.args.clone(),
            allowed_tools: tools.kronn_internal.clone(),
        });
        let command_json = serde_json::to_string(&launch.command).ok()?;
        let args_json = serde_json::to_string(&launch.args).ok()?;
        let env_vars_json =
            serde_json::to_string(crate::agents::runner::KRONN_INTERNAL_CODEX_ENV_VARS).ok()?;
        let enabled_json = serde_json::to_string(&tools.kronn_internal).ok()?;
        return Some(format!(
            "mcp_servers={{\"kronn-internal\"={{command={command_json},args={args_json},env_vars={env_vars_json},startup_timeout_sec=30,enabled_tools={enabled_json},default_tools_approval_mode=\"approve\"}}}}"
        ));
    }
    let mut synced = std::collections::HashMap::new();
    let mut project_servers: Vec<AcpMcpServer> =
        crate::core::mcp_scanner::read_mcp_json(&cwd.to_string_lossy())
            .map(|file| {
                synced = crate::core::mcp_scanner::synced_codex_project_keys(
                    &cwd.to_string_lossy(),
                    &file,
                );
                file.mcp_servers
                    .into_iter()
                    .filter_map(|(id, entry)| {
                        // Kronn supplies this reserved entry below, including
                        // its trusted launch command and env-name allowlist.
                        // A synced project copy would duplicate the TOML key
                        // and make Codex reject the entire bootstrap config.
                        if id == "kronn-internal" {
                            return None;
                        }
                        let command = entry.command.clone()?;
                        (!command.trim().is_empty()
                            && (synced.contains_key(&id)
                                || !crate::core::mcp_scanner::mcp_entry_leaks_secret(&entry))
                            && !entry
                                .args
                                .as_deref()
                                .is_some_and(crate::core::mcp_scanner::mcp_args_carry_secret))
                        .then_some(AcpMcpServer {
                            id,
                            command,
                            args: entry.args.unwrap_or_default(),
                            allowed_tools: Vec::new(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
    project_servers.sort_by(|left, right| left.id.cmp(&right.id));
    let project_servers = broker.authorize_mcp_servers(project_servers);

    // Codex exec cannot ask for MCP approval, even with an unrestricted
    // filesystem sandbox. Use the broker's effective grant, never the sandbox
    // flag (Docker also needs that flag for restricted sessions). Only servers
    // authorized above get this per-turn default, including on resume.
    let mut entries = String::new();
    for mut server in project_servers {
        let host_key = synced.get(&server.id);
        if let Some(key) = host_key {
            if broker.audit_excludes(key) {
                continue;
            }
            server.id.clone_from(key);
        }
        // Codex's own MCP entry key charset (`^[a-zA-Z0-9_-]+$`); a project
        // server whose id doesn't match is skipped rather than producing
        // invalid TOML the whole override would then fail to parse.
        if server.id.is_empty()
            || !server
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            continue;
        }
        let Ok(id_json) = serde_json::to_string(&server.id) else {
            continue;
        };
        let Ok(command_json) = serde_json::to_string(&server.command) else {
            continue;
        };
        let Ok(args_json) = serde_json::to_string(&server.args) else {
            continue;
        };
        let approved;
        let approval = if broker.full_access() {
            r#",default_tools_approval_mode="approve""#
        } else {
            approved = permissions.overrides(cwd, &server);
            approved.as_deref().unwrap_or_default()
        };
        if host_key.is_some() {
            entries.push_str(&format!(
                "{id_json}={{{}}},",
                approval.trim_start_matches(',')
            ));
        } else {
            entries.push_str(&format!(
                "{id_json}={{command={command_json},args={args_json}{approval}}},"
            ));
        }
    }

    if broker.audit_excludes("kronn-internal") {
        return Some(format!("mcp_servers={{{}}}", entries.trim_end_matches(',')));
    }
    let launch = crate::agents::runner::disc_introspection_mcp_command()?;
    broker.register_trusted_mcp_server(&AcpMcpServer {
        id: "kronn-internal".to_owned(),
        command: launch.command.clone(),
        args: launch.args.clone(),
        allowed_tools: Vec::new(),
    });
    let command_json = serde_json::to_string(&launch.command).ok()?;
    let args_json = serde_json::to_string(&launch.args).ok()?;
    let env_vars_json =
        serde_json::to_string(crate::agents::runner::KRONN_INTERNAL_CODEX_ENV_VARS).ok()?;
    // `codex exec` cannot ask: a Kronn tool left on `prompt` is refused (KT-953).
    entries.push_str(&format!(
        "\"kronn-internal\"={{command={command_json},args={args_json},env_vars={env_vars_json},startup_timeout_sec=30,default_tools_approval_mode=\"approve\"}}"
    ));
    Some(format!("mcp_servers={{{entries}}}"))
}

/// One line of `codex exec --json` JSONL output, reduced to what the adapter
/// forwards. Mirrors the upstream `ThreadEvent`/`ThreadItemDetails` shapes
/// (`type` tag, `thread_id`, `item.type`, `item.text`, `usage.*_tokens`)
/// without depending on the `codex-protocol` crate.
enum CodexLineEvent {
    ThreadStarted(Option<String>),
    Text(String),
    ToolCall {
        /// The item id: its start and its end name the same call.
        id: Option<String>,
        name: String,
        trace: Option<Box<crate::agents::tool_trace::ToolTraceUpdate>>,
        denied: Option<Box<(String, String)>>,
        ended: bool,
        /// The item's start or end, by category for the live views.
        activity: crate::agents::activity::ToolActivityUpdate,
    },
    Usage {
        input_tokens: u64,
        output_tokens: u64,
        prompt_cache: PromptCacheUsage,
    },
    Fatal(String),
    Skip,
}

fn parse_codex_line(line: &str) -> CodexLineEvent {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return CodexLineEvent::Skip;
    }
    let Ok(json) = serde_json::from_str::<Value>(trimmed) else {
        // Non-JSON noise (should not happen under --json) — never surfaced
        // as model text.
        return CodexLineEvent::Skip;
    };
    match json.get("type").and_then(Value::as_str).unwrap_or("") {
        "thread.started" => CodexLineEvent::ThreadStarted(
            json.get("thread_id")
                .and_then(Value::as_str)
                .map(str::to_owned),
        ),
        "item.started" | "item.updated" | "item.completed" => match json
            .get("item")
            .and_then(|item| item.get("type"))
            .and_then(Value::as_str)
        {
            Some("agent_message") if json["type"] == "item.completed" => {
                let text = json
                    .pointer("/item/text")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if text.is_empty() {
                    CodexLineEvent::Skip
                } else {
                    CodexLineEvent::Text(text.to_owned())
                }
            }
            Some(
                kind @ ("command_execution" | "file_change" | "mcp_tool_call" | "collab_tool_call"
                | "web_search"),
            ) => {
                let trace = crate::agents::tool_trace::from_codex(&json["item"]);
                use crate::models::ActivityCategory;
                let category = match kind {
                    "command_execution" => ActivityCategory::Execute,
                    "file_change" => ActivityCategory::Edit,
                    "mcp_tool_call" => ActivityCategory::Mcp,
                    "web_search" => ActivityCategory::Web,
                    _ => ActivityCategory::Other,
                };
                let activity = crate::agents::activity::ToolActivityUpdate::of_category(
                    json.pointer("/item/id").and_then(Value::as_str),
                    category,
                );
                CodexLineEvent::ToolCall {
                    id: json
                        .pointer("/item/id")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    name: trace
                        .as_ref()
                        .and_then(|trace| trace.name.clone())
                        .unwrap_or_else(|| kind.to_owned()),
                    trace: trace.map(Box::new),
                    denied: approval_denied(&json).map(Box::new),
                    ended: json["type"] == "item.completed",
                    activity,
                }
            }
            _ => CodexLineEvent::Skip,
        },
        "turn.completed" => {
            let input_tokens = json
                .pointer("/usage/input_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let output_tokens = json
                .pointer("/usage/output_tokens")
                .and_then(Value::as_u64)
                .unwrap_or(0);
            // Codex's `input_tokens` INCLUDES `cached_input_tokens`; the cost
            // computation needs the two apart, and an absent field must stay
            // absent rather than read as zero cached tokens.
            CodexLineEvent::Usage {
                input_tokens,
                output_tokens,
                prompt_cache: PromptCacheUsage {
                    cached_prompt_tokens: json
                        .pointer("/usage/cached_input_tokens")
                        .and_then(Value::as_u64),
                    cache_write_prompt_tokens: json
                        .pointer("/usage/cache_write_input_tokens")
                        .and_then(Value::as_u64),
                },
            }
        }
        "turn.failed" => CodexLineEvent::Fatal(
            json.pointer("/error/message")
                .and_then(Value::as_str)
                .unwrap_or("Codex turn failed")
                .to_owned(),
        ),
        "error" => CodexLineEvent::Fatal(
            json.get("message")
                .and_then(Value::as_str)
                .unwrap_or("Codex reported a fatal error")
                .to_owned(),
        ),
        // item.started / item.updated / turn.started / unrecognized: no
        // user-visible content to forward yet.
        _ => CodexLineEvent::Skip,
    }
}

/// Codex's "upgrade" advice for a model it will not serve can be wrong; the
/// rewrite names the model and the CLI version instead (KT-667).
fn name_model_refusal(message: String) -> String {
    match crate::core::model_catalog::codex_model_refusal_message(&message) {
        Some(named) => {
            tracing::warn!("Codex refused a model: {message}");
            named
        }
        None => message,
    }
}

#[async_trait]
impl AcpTransport for CodexAcpAdapter {
    async fn initialize(
        &self,
        request: AcpInitialize,
    ) -> Result<AcpNegotiatedCapabilities, AcpError> {
        *self.cwd.lock().await = Some(PathBuf::from(&request.cwd));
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
        // Codex only assigns a real thread id after the first turn runs (no
        // "create an empty thread" mode exists). Kronn's own correlation id
        // stands in as the opaque ACP target.
        let target = AcpSessionTarget::new(AcpAgent::Codex, uuid::Uuid::new_v4().to_string())?;
        self.broker
            .bind_protocol_session(&target.session_id)
            .map_err(AcpError::Transport)?;
        Ok(target)
    }

    async fn config_options(&self) -> Vec<AcpConfigOption> {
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
        self.broker
            .bind_protocol_session(&target.session_id)
            .map_err(AcpError::Transport)?;
        if self.thread_id.lock().await.is_some() {
            Ok(())
        } else {
            Err(AcpError::Transport(
                "no Codex thread known to resume".into(),
            ))
        }
    }

    async fn prompt(
        &self,
        _target: &AcpSessionTarget,
        prompt: &str,
        events: mpsc::Sender<AcpSessionEvent>,
    ) -> Result<(), AcpError> {
        let cancel = self.process.begin_turn();
        cancel.check_active()?;
        let cwd = self.cwd.lock().await.clone().ok_or_else(|| {
            AcpError::Transport("Codex ACP adapter prompted before initialize".into())
        })?;
        let known_thread = self.thread_id.lock().await.clone();

        let mut args = self.turn_args(known_thread.as_ref());
        args.push("--json".into());
        // Read-only workflow launches also reuse the direct argv, including
        // this flag, but still need the project MCP override below.
        if self.launch.worker_args.is_none() {
            args.push("--skip-git-repo-check".into());
        }
        let store = self.store.as_ref().filter(|_| {
            !self.broker.full_access()
                && self.launch.worker_context.is_none()
                && self.launch.worker_args.is_none()
                && self.launch.workflow_step_context.is_none()
                && self.launch.step_tools.is_none()
                && self.launch.audit_run_id.is_none()
        });
        let mut permissions = TurnPermissions::default();
        if let Some(store) = store {
            permissions.known = store.mcp_permissions().await;
        }
        if self.launch.worker_context.is_none() {
            args.push("-c".into());
            args.push(
                codex_project_mcp_override(
                    &cwd,
                    &self.broker,
                    self.launch.step_tools.as_ref(),
                    &mut permissions,
                )
                .ok_or_else(|| {
                    AcpError::Transport(
                        "Codex ACP adapter cannot build its project-scoped MCP configuration"
                            .into(),
                    )
                })?,
            );
        }
        if let Some(model) = &self.model {
            args.push("--model".into());
            args.push(model.clone());
        }
        if let Some(effort) = &self.reasoning_effort {
            args.push("-c".into());
            args.push(format!(
                "model_reasoning_effort={}",
                serde_json::to_string(effort).unwrap_or_else(|_| "\"\"".into())
            ));
        }
        args.extend(self.sandbox_args(known_thread.is_some()));
        args.push("-".into());

        let mut child = crate::agents::runner::try_spawn_granted(
            &self.program,
            None,
            &args,
            &cwd,
            "OPENAI_API_KEY",
            self.launch.api_key.as_deref(),
            SpawnIo::Adapter(&[]),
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
            self.launch.codex_room.as_ref(),
            &self.registered(),
        )?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| AcpError::Transport("codex stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AcpError::Transport("codex stdout unavailable".into()))?;
        let stderr = StderrTail::capture(child.stderr.take());
        self.process.install(child, &cancel).await?;
        if let Err(error) = stdin.write_all(prompt.as_bytes()).await {
            return Err(self
                .process
                .prompt_write_failure("codex", "write codex prompt", error, &cancel, stderr)
                .await);
        }
        if let Err(error) = stdin.shutdown().await {
            return Err(self
                .process
                .prompt_write_failure("codex", "close codex prompt stdin", error, &cancel, stderr)
                .await);
        }
        drop(stdin);

        let mut lines = crate::agents::runner::lossy_lines(stdout);
        let mut fatal: Option<String> = None;
        // Dropped with this turn, however it ends.
        let mut session_watch = None;
        self.session_followed.store(false, Ordering::Relaxed);
        loop {
            let line = cancel.next_line(&mut lines).await;
            if let Ok(Some(line)) = &line {
                if let Some(report) = crate::core::network_outage::codex_transport_failure(line) {
                    let _ = events
                        .send(AcpSessionEvent::ProviderUnreachable(report))
                        .await;
                }
            }
            match line {
                Ok(Some(line)) => match parse_codex_line(&line) {
                    CodexLineEvent::ThreadStarted(Some(thread)) => {
                        *self.thread_id.lock().await = Some(thread.clone());
                        session_watch = self.codex_home.as_deref().map(|home| {
                            SessionWatch::start(
                                home,
                                &thread,
                                self.session_poll,
                                self.session_followed.clone(),
                                events.clone(),
                            )
                        });
                        let _ = events.send(AcpSessionEvent::NativeSessionId(thread)).await;
                    }
                    CodexLineEvent::ThreadStarted(None) => {}
                    CodexLineEvent::Text(text) => {
                        let _ = events.send(AcpSessionEvent::TextDelta(text)).await;
                    }
                    CodexLineEvent::ToolCall {
                        id,
                        name,
                        trace,
                        denied,
                        ended,
                        activity,
                    } => {
                        if let (Some(store), Some(denied)) = (store, denied) {
                            let (server, tool) = *denied;
                            if let Some(request) = permissions.denied(server, tool) {
                                store.request_tool(request);
                            }
                        }
                        let _ = events.send(AcpSessionEvent::ToolActivity(activity)).await;
                        let _ = events
                            .send(AcpSessionEvent::ToolCall {
                                id: id.clone(),
                                name,
                            })
                            .await;
                        if let Some(trace) = trace {
                            let _ = events.send(AcpSessionEvent::ToolTrace(*trace)).await;
                        }
                        if ended {
                            let _ = events.send(AcpSessionEvent::ToolCallEnded { id }).await;
                        }
                    }
                    CodexLineEvent::Usage {
                        input_tokens,
                        output_tokens,
                        prompt_cache,
                    } => {
                        let _ = events
                            .send(AcpSessionEvent::Usage {
                                input_tokens,
                                output_tokens,
                                prompt_cache,
                            })
                            .await;
                    }
                    CodexLineEvent::Fatal(message) => fatal = Some(message),
                    // Reasoning and other items shown to no one still prove
                    // the run alive to its inactivity watchdog.
                    CodexLineEvent::Skip => {
                        if crate::agents::activity::is_reasoning_frame(&line) {
                            let _ = events.send(AcpSessionEvent::Thought).await;
                        } else if crate::acp::is_runtime_frame(&line) {
                            let _ = events.send(AcpSessionEvent::Activity).await;
                        }
                    }
                },
                Ok(None) => break,
                Err(error) => {
                    return Err(stderr
                        .into_error("codex", format!("read codex stdout: {error}"))
                        .await);
                }
            }
        }

        drop(session_watch);
        let status = self.process.wait(&cancel).await?;

        if let Some(message) = fatal {
            return Err(AcpError::Transport(name_model_refusal(message)));
        }
        if !status.success() {
            return Err(
                match stderr
                    .into_error("codex", format!("codex exited with status {status}"))
                    .await
                {
                    AcpError::Transport(message) => {
                        AcpError::Transport(name_model_refusal(message))
                    }
                    other => other,
                },
            );
        }
        stderr.discard("codex").await;
        let _ = events.send(AcpSessionEvent::Completed).await;
        Ok(())
    }

    async fn cancel(&self, _target: &AcpSessionTarget) -> Result<(), AcpError> {
        self.process.cancel().await
    }

    async fn shutdown(&self) -> Result<(), AcpError> {
        self.process.cancel().await
    }

    async fn native_session_id(&self, _target: &AcpSessionTarget) -> Option<String> {
        self.thread_id.lock().await.clone()
    }

    fn missing_signal(&self) -> Option<&'static str> {
        Some(if self.session_followed.load(Ordering::Relaxed) {
            "and its session file did not grow either"
        } else {
            "and Kronn found no session file to follow"
        })
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::acp::AcpHost;

    fn init_request(cwd: &str) -> AcpInitialize {
        AcpInitialize {
            protocol_version: 1,
            cwd: cwd.into(),
            mcp_servers: vec![],
        }
    }

    async fn drain(mut rx: mpsc::Receiver<AcpSessionEvent>) -> Vec<AcpSessionEvent> {
        let mut events = Vec::new();
        while let Some(event) = rx.recv().await {
            events.push(event);
        }
        events
    }

    /// R24 — a Codex item reaches the live views as its category, once per
    /// item id from its start to its end, never by its command or tool name.
    #[test]
    fn a_codex_item_feeds_the_live_views_by_category_once() {
        use crate::models::ActivityCategory;
        let lines = [
            r#"{"type":"item.started","item":{"id":"i9","type":"command_execution","command":"mysql -phunter2","status":"in_progress"}}"#,
            r#"{"type":"item.completed","item":{"id":"i9","type":"command_execution","command":"mysql -phunter2","aggregated_output":"","exit_code":0,"status":"completed"}}"#,
            r#"{"type":"item.started","item":{"id":"i10","type":"mcp_tool_call","server":"hunter2","tool":"hunter2_tool","status":"in_progress"}}"#,
        ];
        let mut recent = crate::agents::activity::RecentActivity::default();
        let mut counted = 0;
        for line in lines {
            let CodexLineEvent::ToolCall { activity, .. } = parse_codex_line(line) else {
                panic!("a tool item: {line}");
            };
            assert!(!format!("{activity:?}").contains("hunter2"));
            counted += usize::from(recent.apply(&activity));
        }
        assert_eq!(counted, 2, "one count per item id");
        let shown: Vec<_> = recent
            .snapshot()
            .entries
            .iter()
            .map(|e| e.category)
            .collect();
        assert_eq!(shown, [ActivityCategory::Mcp, ActivityCategory::Execute]);
    }

    #[test]
    fn parses_the_verified_openai_codex_exec_events_shape() {
        assert!(matches!(
            parse_codex_line(r#"{"type":"thread.started","thread_id":"th-1"}"#),
            CodexLineEvent::ThreadStarted(Some(id)) if id == "th-1"
        ));
        assert!(matches!(
            parse_codex_line(
                r#"{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"hi"}}"#
            ),
            CodexLineEvent::Text(text) if text == "hi"
        ));
        assert!(matches!(
            parse_codex_line(
                r#"{"type":"item.completed","item":{"id":"i2","type":"command_execution","command":"ls","aggregated_output":"","exit_code":0,"status":"completed"}}"#
            ),
            CodexLineEvent::ToolCall { name, ended: true, .. } if name == "command_execution"
        ));
        assert!(matches!(
            parse_codex_line(
                r#"{"type":"turn.completed","usage":{"input_tokens":3,"cached_input_tokens":0,"cache_write_input_tokens":0,"output_tokens":5,"reasoning_output_tokens":0}}"#
            ),
            CodexLineEvent::Usage {
                input_tokens: 3,
                output_tokens: 5,
                prompt_cache: PromptCacheUsage {
                    cached_prompt_tokens: Some(0),
                    cache_write_prompt_tokens: Some(0),
                },
            }
        ));
        assert!(matches!(
            parse_codex_line(r#"{"type":"turn.failed","error":{"message":"boom"}}"#),
            CodexLineEvent::Fatal(message) if message == "boom"
        ));
        assert!(matches!(
            parse_codex_line(r#"{"type":"turn.started"}"#),
            CodexLineEvent::Skip
        ));
    }

    #[test]
    fn turn_usage_carries_the_cached_share_of_the_input_and_keeps_absence_absent() {
        // The real KT-837 counters (`total_token_usage` of the Codex journal).
        let CodexLineEvent::Usage {
            input_tokens,
            output_tokens,
            prompt_cache,
        } = parse_codex_line(
            r#"{"type":"turn.completed","usage":{"input_tokens":25209778,"cached_input_tokens":24851584,"output_tokens":51617,"reasoning_output_tokens":18354}}"#,
        )
        else {
            panic!("turn.completed carries usage");
        };
        assert_eq!((input_tokens, output_tokens), (25_209_778, 51_617));
        assert_eq!(prompt_cache.cached_prompt_tokens, Some(24_851_584));
        // Not in the payload: not reported, which is not zero.
        assert_eq!(prompt_cache.cache_write_prompt_tokens, None);

        let CodexLineEvent::Usage { prompt_cache, .. } = parse_codex_line(
            r#"{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":2}}"#,
        ) else {
            panic!("turn.completed carries usage");
        };
        assert_eq!(prompt_cache, PromptCacheUsage::default());
    }

    /// A fixture "codex" that always reports `thread.started` with a fixed
    /// id derived from whether `resume` was passed, so the test can verify
    /// which invocation shape actually ran. Every other flag the adapter
    /// passes (`--json`, `--skip-git-repo-check`, `-c ...`, `--sandbox=...`)
    /// is simply ignored, the way a real shell script would.
    /// KT-2160: `resume` must be an argument of its own, since another
    /// argument (the bridge script's path) may contain the word.
    const FIXTURE_BODY: &str = r#"
        # Do not report completion before the adapter finishes writing stdin.
        cat >/dev/null
        shape=create
        for arg in "$@"; do
          [ "$arg" = resume ] && shape=resume
        done
        case "$shape" in
          resume)
            printf '%s\n' '{"type":"thread.started","thread_id":"th-resumed"}'
            printf '%s\n' '{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"resumed"}}'
            ;;
          *)
            printf '%s\n' '{"type":"thread.started","thread_id":"th-first"}'
            printf '%s\n' '{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"created"}}'
            ;;
        esac
        printf '%s\n' '{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":2}}'
        "#;

    #[tokio::test]
    async fn create_session_does_not_spawn_a_process_first_prompt_captures_the_thread_id() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), FIXTURE_BODY);
        let adapter = std::sync::Arc::new(CodexAcpAdapter::new_with_program(
            fixture.to_string_lossy(),
            None,
            false,
            None,
        ));
        let mut host = AcpHost::new(1, adapter.clone());
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        assert_eq!(target.agent, AcpAgent::Codex);
        assert!(adapter.native_session_id(&target).await.is_none());

        // Exceed pipe capacity so a fixture that exits before reading fails reliably.
        let prompt = "large prompt with unicode: é🙂\n".repeat(32_768);
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, &prompt, tx)
            .await
            .unwrap_or_else(|error| panic!("first prompt failed: {error}"));
        let events = drain(rx).await;
        assert!(events.contains(&AcpSessionEvent::TextDelta("created".into())));
        assert_eq!(
            adapter.native_session_id(&target).await,
            Some("th-first".to_owned())
        );
    }

    /// KT-2160 — the bridge executable under a `claude-resume` folder puts the word inside an
    /// argument of the first turn: the fixture still takes the fresh-session branch.
    #[test]
    fn a_path_holding_resume_keeps_the_fixture_on_a_fresh_session() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = dir.path().join("claude-resume").join("kronn-mcp");
        std::fs::create_dir_all(bridge.parent().unwrap()).unwrap();
        std::fs::write(&bridge, b"bridge fixture").unwrap();
        let bridge = bridge.to_string_lossy().into_owned();
        let argv = dir.path().join("argv.txt");
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            &format!(
                "printf '%s\\n' \"$@\" > '{}'\n{FIXTURE_BODY}",
                argv.display()
            ),
        );
        // The override is per thread: a current-thread runtime keeps every read on this one.
        let (events, thread) = crate::core::child_env::with_withheld_env(
            &[("KRONN_INTERNAL_MCP_EXECUTABLE", bridge.as_str())],
            || {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap()
                    .block_on(async {
                        let adapter = std::sync::Arc::new(CodexAcpAdapter::new_with_program(
                            fixture.to_string_lossy(),
                            None,
                            false,
                            None,
                        ));
                        let mut host = AcpHost::new(1, adapter.clone());
                        host.negotiate(init_request(&dir.path().to_string_lossy()))
                            .await
                            .unwrap();
                        let target = host.create_session().await.unwrap();
                        let (tx, rx) = mpsc::channel(16);
                        host.prompt(&target, "hello", tx).await.unwrap();
                        (drain(rx).await, adapter.native_session_id(&target).await)
                    })
            },
        );

        let args = std::fs::read_to_string(&argv).unwrap();
        let command = serde_json::to_string(&bridge).unwrap();
        assert!(
            args.lines().any(|arg| arg.contains(&command)),
            "the bridge path is not an argument: {args}"
        );
        assert!(!args.lines().any(|arg| arg == "resume"), "argv: {args}");
        assert!(
            events.contains(&AcpSessionEvent::TextDelta("created".into())),
            "{events:?}"
        );
        assert_eq!(thread, Some("th-first".to_owned()));
    }

    #[tokio::test]
    async fn prompt_forwards_resolved_effort_to_the_cli() {
        let dir = tempfile::tempdir().unwrap();
        let argv = dir.path().join("argv.txt");
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), &format!(
            "printf '%s\\n' \"$*\" > '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"thread.started\",\"thread_id\":\"th-effort\"}}'\nprintf '%s\\n' '{{\"type\":\"turn.completed\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}'",
            argv.display(),
        ));
        let adapter = CodexAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            ..CodexAcpAdapter::new(
                Some("gpt-test".into()),
                Some("high".into()),
                false,
                None,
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
        assert!(
            args.contains("model_reasoning_effort=\"high\""),
            "argv: {args}"
        );
    }

    #[tokio::test]
    async fn a_second_turn_resumes_the_captured_thread() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), FIXTURE_BODY);
        let adapter = std::sync::Arc::new(CodexAcpAdapter::new_with_program(
            fixture.to_string_lossy(),
            None,
            false,
            None,
        ));
        let mut host = AcpHost::new(1, adapter.clone());
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();

        let prompt = "large prompt with unicode: é🙂\n".repeat(32_768);
        let (tx, _rx) = mpsc::channel(16);
        host.prompt(&target, &prompt, tx).await.unwrap();

        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, &prompt, tx).await.unwrap();
        let events = drain(rx).await;
        assert!(events.contains(&AcpSessionEvent::TextDelta("resumed".into())));
    }

    #[tokio::test]
    async fn a_resumed_turn_keeps_the_full_access_sandbox() {
        let dir = tempfile::tempdir().unwrap();
        let argv = dir.path().join("argv.txt");
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            &format!(
                "printf '%s\\n' \"$*\" > '{}'\n{FIXTURE_BODY}",
                argv.display(),
            ),
        );
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"Playwright":{"command":"npx","args":["@playwright/mcp"]}}}"#,
        )
        .unwrap();
        let adapter = std::sync::Arc::new(CodexAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            ..CodexAcpAdapter::new(
                None,
                None,
                true,
                Some("th-persisted".into()),
                None,
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "resume"),
            )
        });
        let mut host = AcpHost::new(1, adapter.clone());
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, _rx) = mpsc::channel(16);
        host.prompt(&target, "hello", tx).await.unwrap();
        let args = std::fs::read_to_string(argv).unwrap();
        assert!(args.contains("resume th-persisted"), "argv: {args}");
        assert!(args.contains(r#""Playwright"={command="npx",args=["@playwright/mcp"],default_tools_approval_mode="approve"}"#), "argv: {args}");
        assert!(
            args.contains("sandbox_mode=\"danger-full-access\""),
            "argv: {args}"
        );
        assert!(!args.contains("--sandbox"), "argv: {args}");
    }

    #[tokio::test]
    async fn a_restart_reconstructs_the_adapter_seeded_with_the_persisted_thread_id() {
        // Simulates a Kronn restart: no in-process history, but a previously
        // persisted native thread id is fed back in at construction time.
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), FIXTURE_BODY);
        let adapter = std::sync::Arc::new(CodexAcpAdapter::new_with_program(
            fixture.to_string_lossy(),
            None,
            false,
            Some("th-from-before-restart".to_owned()),
        ));
        let mut host = AcpHost::new(1, adapter.clone());
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        host.resume_session(&target)
            .await
            .expect("a seeded thread id must make resume_session succeed");

        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "hello", tx).await.unwrap();
        let events = drain(rx).await;
        assert!(events.contains(&AcpSessionEvent::TextDelta("resumed".into())));
    }

    #[tokio::test]
    async fn resume_session_without_any_known_thread_is_a_clear_error() {
        let dir = tempfile::tempdir().unwrap();
        let adapter = CodexAcpAdapter::new_with_program("sh", None, false, None);
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let error = host.resume_session(&target).await.unwrap_err();
        assert!(matches!(error, AcpError::Transport(_)));
    }

    #[tokio::test]
    async fn a_missing_binary_surfaces_as_a_transport_error_not_a_panic() {
        let dir = tempfile::tempdir().unwrap();
        let adapter =
            CodexAcpAdapter::new_with_program("kronn-nonexistent-codex-binary", None, false, None);
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, _rx) = mpsc::channel(16);
        let error = host.prompt(&target, "hi", tx).await.unwrap_err();
        assert!(matches!(error, AcpError::Transport(_)));
    }

    async fn prompt_fixture(body: &str, prompt: &str) -> Result<Vec<AcpSessionEvent>, AcpError> {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(dir.path(), body);
        let adapter =
            CodexAcpAdapter::new_with_program(fixture.to_string_lossy(), None, false, None);
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(30),
            host.prompt(&target, prompt, tx),
        )
        .await
        .expect("an adapter turn must never hang on its child's pipes");
        let events = drain(rx).await;
        result.map(|()| events)
    }

    #[tokio::test]
    #[cfg(unix)] // fixture is a POSIX shell script (printf, cat) standing in for the codex CLI
    async fn a_prompt_write_to_a_dead_process_reports_its_exit_and_stderr() {
        // More than a pipe buffer: the write cannot complete once the child is gone.
        let prompt = "x".repeat(1 << 20);
        let error = prompt_fixture(
            "printf '%s\\n' 'Error: not logged in, run codex login' >&2\nexit 1",
            &prompt,
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("codex exited with status exit status: 1"),
            "{error}"
        );
        assert!(error.contains("before reading its prompt"), "{error}");
        assert!(error.contains("not logged in, run codex login"), "{error}");
    }

    /// KT-667 — Codex's "upgrade" advice for a model it will not serve is
    /// replaced by the model and the CLI constraint before it reaches anyone.
    #[tokio::test]
    #[cfg(unix)] // fixture is a POSIX shell script (printf, cat) standing in for the codex CLI
    async fn a_model_refusal_names_the_model_instead_of_advising_an_upgrade() {
        let error = prompt_fixture(
            "cat >/dev/null\ncat <<'JSON'\n{\"type\":\"error\",\"message\":\"The 'gpt-5.6-sol' model requires a newer version of Codex. Please upgrade to the latest app or CLI and try again.\"}\nJSON\nexit 1",
            "hi",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(
            error.contains("Codex refused model `gpt-5.6-sol`"),
            "{error}"
        );
        assert!(!error.contains("Please upgrade"), "{error}");
    }

    #[tokio::test]
    #[cfg(unix)] // fixture is a POSIX shell script (printf, cat) standing in for the codex CLI
    async fn a_failed_exit_surfaces_the_stderr_tail() {
        let error = prompt_fixture(
            "cat >/dev/null\nprintf '%s\\n' 'early noise' >&2\nprintf '%s\\n' 'fatal: model not available' >&2\nexit 3",
            "hi",
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(error.contains("codex exited with status"), "{error}");
        assert!(error.contains("fatal: model not available"), "{error}");
    }

    #[tokio::test]
    #[cfg(unix)] // fixture is a POSIX shell script (printf, cat) standing in for the codex CLI
    async fn stderr_is_drained_and_never_reaches_the_event_stream() {
        // Far past a pipe buffer before stdin is read: an undrained pipe would stall here.
        let events = prompt_fixture(
            "head -c 1048576 /dev/zero | tr '\\0' 'e' >&2\ncat >/dev/null\nprintf '%s\\n' '{\"type\":\"item.completed\",\"item\":{\"id\":\"i1\",\"type\":\"agent_message\",\"text\":\"done\"}}'",
            "hi",
        )
        .await
        .unwrap();
        assert!(events.contains(&AcpSessionEvent::TextDelta("done".into())));
        assert!(events
            .iter()
            .all(|event| !format!("{event:?}").contains("eee")));
    }

    #[tokio::test]
    async fn cancel_kills_the_live_subprocess_and_the_turn_reports_cancelled() {
        let dir = tempfile::tempdir().unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            r#"printf '%s\n' '{"type":"item.completed","item":{"type":"command_execution","command":"fixture-ready"}}'
exec sleep 30"#,
        );
        let adapter = std::sync::Arc::new(CodexAcpAdapter::new_with_program(
            fixture.to_string_lossy(),
            None,
            false,
            None,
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

    #[tokio::test]
    // The bridge command reads KRONN_DISC_INTROSPECTION_MCP, which other tests set.
    #[serial_test::serial]
    async fn kronn_internal_mcp_override_forwards_only_env_var_names_never_values() {
        // The adapter replaces Codex's global MCP table with this project's
        // canonical non-secret servers plus the internal bridge. Only the
        // bridge's narrow env-var NAMES may appear in argv, never values.
        let dir = tempfile::tempdir().unwrap();
        let argv_file = dir.path().join("argv.txt");
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            &format!(
                r#"printf '%s\n' "$*" > '{}'
                cat >/dev/null
                printf '%s\n' '{{"type":"thread.started","thread_id":"th-1"}}'
                printf '%s\n' '{{"type":"turn.completed","usage":{{"input_tokens":1,"output_tokens":2}}}}'"#,
                argv_file.display()
            ),
        );
        let adapter =
            CodexAcpAdapter::new_with_program(fixture.to_string_lossy(), None, false, None);
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&dir.path().to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "hello", tx).await.unwrap();
        drain(rx).await;

        let argv = std::fs::read_to_string(&argv_file).unwrap();
        assert!(
            argv.contains("mcp_servers={"),
            "scoped override missing: {argv}"
        );
        assert!(
            argv.contains("kronn-internal"),
            "internal bridge missing: {argv}"
        );
        for var in crate::agents::runner::KRONN_INTERNAL_CODEX_ENV_VARS {
            assert!(argv.contains(var), "{var} must be listed by name: {argv}");
        }
    }

    #[tokio::test]
    async fn a_discussion_tool_approval_reaches_the_next_codex_turn() {
        use crate::agents::runner::AcpSessionStore;
        let dir = tempfile::tempdir().unwrap();
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        db.with_conn(|conn| {
            conn.execute("INSERT INTO discussions (id,title,agent,created_at,updated_at) VALUES ('d','Test','Codex','now','now')", [])?;
            Ok(())
        }).await.unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"Playwright":{"command":"npx","args":["@playwright/mcp"]}}}"#,
        )
        .unwrap();
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            r#"
            cat >/dev/null
            printf '%s\n' '{"type":"thread.started","thread_id":"th-test"}'
            case "$*" in
              *'"browser_navigate"={approval_mode="approve"}'*)
                printf '%s\n' '{"type":"item.completed","item":{"id":"m","type":"agent_message","text":"approved"}}' ;;
              *)
                printf '%s\n' '{"type":"item.completed","item":{"id":"i","type":"mcp_tool_call","server":"Playwright","tool":"browser_navigate","status":"failed","error":{"message":"MCP tool call cancelled: interactive approval is unavailable in exec mode"}}}' ;;
            esac
            printf '%s\n' '{"type":"turn.completed","usage":{"input_tokens":1,"output_tokens":1}}'
        "#,
        );
        let turn = |store, resume| {
            CodexAcpAdapter::new(
                None,
                None,
                false,
                resume,
                Some("d".into()),
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "d"),
            )
            .with_program(&fixture)
            .with_discussion_store(Some(store))
        };
        let store = AcpSessionStore::new(db.clone(), "d");
        run_one_turn(turn(store.clone(), None), dir.path()).await;
        let mut cards = store.take_tool_requests();
        assert_eq!(cards.len(), 1);
        let request = cards.pop().unwrap();
        db.with_conn(move |conn| {
            request.record(conn, "d", "m")?;
            crate::db::discussion_mcp::approve(conn, "d", "m", &request.key, "Human")
        })
        .await
        .unwrap();
        let next = AcpSessionStore::new(db, "d");
        let events = run_one_turn(turn(next.clone(), Some("th-test".into())), dir.path()).await;
        assert!(events.contains(&AcpSessionEvent::TextDelta("approved".into())));
        assert!(next.take_tool_requests().is_empty());
    }

    #[test]
    fn only_a_native_approval_denial_requests_a_discussion_tool() {
        let mut event = serde_json::json!({"type": "item.completed", "item": {
            "id": "i1", "type": "mcp_tool_call", "server": "Playwright",
            "tool": "browser_navigate", "status": "failed",
            "error": {"message": "MCP tool call cancelled: interactive approval is unavailable in exec mode"}
        }});
        let (server, tool) = approval_denied(&event).unwrap();
        event["item"]["type"] = "agent_message".into();
        assert_eq!(approval_denied(&event), None);
        event["item"]["type"] = "mcp_tool_call".into();
        event["item"]["error"]["message"] = "Browser is missing".into();
        assert_eq!(approval_denied(&event), None);

        let mut turn = TurnPermissions::default();
        let mut launch = AcpMcpServer {
            id: server.clone(),
            command: "npx".into(),
            args: vec!["@playwright/mcp".into()],
            allowed_tools: vec![],
        };
        let cwd = Path::new("workspace");
        assert!(turn.denied(server.clone(), tool.clone()).is_none());
        assert_eq!(turn.overrides(cwd, &launch), None);
        let grant = turn.denied(server.clone(), tool.clone()).unwrap();
        turn.known.pending.push(grant.clone());
        assert!(turn.denied(server.clone(), tool.clone()).is_none());
        assert_eq!(turn.overrides(cwd, &launch), None);
        turn.known.pending.clear();
        turn.known.approved.push(grant);
        assert!(turn.denied(server, tool).is_none());
        let approved = turn.overrides(cwd, &launch).unwrap();
        let document = format!("Playwright={{command=\"npx\"{approved}}}");
        let parsed = toml::from_str::<toml::Value>(&document).unwrap();
        let entry = &parsed["Playwright"];
        assert!(entry.get("default_tools_approval_mode").is_none());
        assert_eq!(entry["tools"].as_table().unwrap().len(), 1);
        assert_eq!(
            entry["tools"]["browser_navigate"]["approval_mode"].as_str(),
            Some("approve")
        );
        assert_eq!(turn.overrides(Path::new("other-project"), &launch), None);
        launch.args.push("--isolated".into());
        assert_eq!(turn.overrides(cwd, &launch), None);
    }

    #[test]
    #[serial_test::serial]
    fn synced_project_tools_use_the_codex_key_without_exposing_credentials() {
        let project = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        std::fs::create_dir(project.path().join(".kronn")).unwrap();
        let project_owner = project.path().join(".kronn/mcp-managed.json");
        std::fs::write(
            &project_owner,
            r#"{"version":1,"files":{".mcp.json":["aws cloudwatch"]}}"#,
        )
        .unwrap();
        let label = "aws cloudwatch";
        let key = "aws-cloudwatch";
        let entry = serde_json::json!({"command":"uvx","args":["mock-server"],
            "env":{"FAKE_REGION":"test-only-value"}});
        let write_project = |entries: Value| {
            std::fs::write(
                project.path().join(".mcp.json"),
                serde_json::to_vec(&serde_json::json!({"mcpServers":entries})).unwrap(),
            )
            .unwrap();
        };
        write_project(serde_json::json!({label:entry}));
        let config = r#"[mcp_servers.aws-cloudwatch]
command = "uvx"
args = ["mock-server"]
env = { FAKE_REGION = "test-only-value" }
"#;
        let path = home.path().join("config.toml");
        std::fs::write(&path, config).unwrap();
        let ownership = home.path().join("kronn-mcp-state.json");
        std::fs::write(&ownership, r#"{"version":1,"keys":["aws-cloudwatch"]}"#).unwrap();

        let render = |full, turn: &mut TurnPermissions| {
            let broker = AcpPermissionBroker::scoped(
                full,
                AcpSessionScope::new(Some(project.path().to_path_buf()), "discussion"),
            );
            let old = crate::core::child_env::var_os("CODEX_HOME");
            crate::core::child_env::set_var("CODEX_HOME", home.path());
            let rendered = codex_project_mcp_override(project.path(), &broker, None, turn);
            if let Some(old) = old {
                crate::core::child_env::set_var("CODEX_HOME", old);
            } else {
                crate::core::child_env::remove_var("CODEX_HOME");
            }
            let raw = rendered.unwrap();
            assert!(!raw.contains("test-only-value") && !raw.contains("FAKE_REGION"));
            toml::from_str::<toml::Value>(&raw).unwrap()["mcp_servers"]
                .as_table()
                .unwrap()
                .clone()
        };
        let full = render(true, &mut TurnPermissions::default());
        assert!(
            full.contains_key(key),
            "missing synced server under its Codex key"
        );
        assert_eq!(
            full[key]["default_tools_approval_mode"].as_str(),
            Some("approve")
        );
        assert!(!full.contains_key(label));
        let mut turn = TurnPermissions::default();
        let restricted = render(false, &mut turn);
        assert!(restricted[key].get("default_tools_approval_mode").is_none());
        let tool = "execute_log_insights_query";
        let grant = turn
            .denied(key.into(), tool.into())
            .expect("offer a discussion grant");
        turn.known.approved.push(grant);
        let allowed = render(false, &mut turn);
        assert_eq!(
            allowed[key]["tools"][tool]["approval_mode"].as_str(),
            Some("approve")
        );
        assert!(allowed[key].get("default_tools_approval_mode").is_none());

        // A matching label alone never authorizes a different host launch.
        let omitted = || assert!(!render(true, &mut TurnPermissions::default()).contains_key(key));
        for changed in [
            config.replace("test-only-value", "other"),
            config.replace("mock-server", "other"),
            config.replace("uvx", "other"),
            format!("{config}enabled = false\n"),
        ] {
            std::fs::write(&path, changed).unwrap();
            omitted();
        }
        std::fs::write(&path, config).unwrap();
        write_project(serde_json::json!({label:entry,"aws_cloudwatch":entry}));
        omitted();
        write_project(serde_json::json!({label:entry}));
        std::fs::remove_file(ownership).unwrap();
        omitted();
    }

    #[test]
    #[serial_test::serial]
    fn only_full_access_preapproves_the_projects_authorized_mcp_tools() {
        let project = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        for (dir, command) in [(&project, "npx"), (&other, "different-command")] {
            std::fs::write(
                dir.path().join(".mcp.json"),
                serde_json::to_vec(&serde_json::json!({"mcpServers": {
                    "Playwright": {"command": command, "args": ["@playwright/mcp"]},
                    "invalid.name": {"command": "ignored"},
                }}))
                .unwrap(),
            )
            .unwrap();
        }
        for full_access in [false, true] {
            let broker = AcpPermissionBroker::scoped(
                full_access,
                AcpSessionScope::new(Some(project.path().to_path_buf()), "discussion"),
            );
            let servers = |dir: &Path, tools| {
                let config = codex_project_mcp_override(
                    dir,
                    &broker,
                    tools,
                    &mut TurnPermissions::default(),
                )
                .unwrap();
                toml::from_str::<toml::Value>(&config).unwrap()["mcp_servers"]
                    .as_table()
                    .unwrap()
                    .clone()
            };
            let own = servers(project.path(), None);
            assert_eq!(own.len(), 2);
            assert_eq!(own["Playwright"]["command"].as_str(), Some("npx"));
            assert_eq!(
                own["Playwright"]
                    .get("default_tools_approval_mode")
                    .and_then(toml::Value::as_str),
                full_access.then_some("approve"),
            );
            assert_eq!(
                own["kronn-internal"]["default_tools_approval_mode"].as_str(),
                Some("approve")
            );
            assert!(!servers(other.path(), None).contains_key("Playwright"));
            let step = crate::models::StepTools {
                cli: vec![],
                kronn_internal: vec!["disc_meta".into()],
            };
            assert!(!servers(project.path(), Some(&step)).contains_key("Playwright"));
        }
    }

    #[test]
    fn an_audit_session_override_has_no_kronn_internal_and_stays_valid_toml() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers": {"Git": {"command": "git-mcp", "args": ["serve"]}}}"#,
        )
        .unwrap();
        let broker = AcpPermissionBroker::scoped(
            false,
            AcpSessionScope::new(Some(dir.path().to_path_buf()), "unbound-discussion"),
        );
        let _audit = crate::core::audit_mcp_filter::AuditSessionGuard::enter(dir.path());
        let config =
            codex_project_mcp_override(dir.path(), &broker, None, &mut TurnPermissions::default())
                .unwrap();
        let parsed: toml::Value = toml::from_str(&config).expect("valid TOML");
        let servers = parsed["mcp_servers"].as_table().unwrap();
        assert_eq!(servers.keys().collect::<Vec<_>>(), ["Git"]);
    }

    #[test]
    // The bridge command reads KRONN_DISC_INTROSPECTION_MCP, which other tests set.
    #[serial_test::serial]
    fn project_internal_bridge_is_replaced_once_in_valid_toml() {
        let dir = tempfile::tempdir().unwrap();
        let launch = crate::agents::runner::disc_introspection_mcp_command().unwrap();
        for project_bridge in [
            serde_json::json!({"command": launch.command, "args": launch.args}),
            serde_json::json!({"command": "project-provided-bridge", "args": ["project-argument"]}),
        ] {
            std::fs::write(
                dir.path().join(".mcp.json"),
                serde_json::to_vec(&serde_json::json!({"mcpServers": {
                    "kronn-internal": project_bridge,
                    "project-safe": {"command": "safe-server", "args": ["serve"]},
                }}))
                .unwrap(),
            )
            .unwrap();
            let broker = AcpPermissionBroker::scoped(
                false,
                AcpSessionScope::new(
                    Some(dir.path().to_path_buf()),
                    "project-with-internal-bridge",
                ),
            );
            let config = codex_project_mcp_override(
                dir.path(),
                &broker,
                None,
                &mut TurnPermissions::default(),
            )
            .unwrap();
            let parsed: toml::Value = toml::from_str(&config)
                .expect("the project internal bridge must not duplicate the reserved TOML key");
            let servers = parsed["mcp_servers"].as_table().unwrap();
            assert_eq!(servers.len(), 2);
            assert_eq!(
                servers["project-safe"]["command"].as_str(),
                Some("safe-server")
            );
            let internal = &servers["kronn-internal"];
            assert_eq!(internal["command"].as_str(), Some(launch.command.as_str()));
            let args: Vec<_> = internal["args"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap())
                .collect();
            assert_eq!(args, launch.args);
            let env_names: Vec<_> = internal["env_vars"]
                .as_array()
                .unwrap()
                .iter()
                .map(|value| value.as_str().unwrap())
                .collect();
            assert_eq!(
                env_names,
                crate::agents::runner::KRONN_INTERNAL_CODEX_ENV_VARS
            );
            assert!(internal.get("env").is_none());
            assert_eq!(
                internal["default_tools_approval_mode"].as_str(),
                Some("approve"),
                "`codex exec` cannot ask, so Kronn's own tools must be pre-approved"
            );
            assert!(servers["project-safe"]
                .get("default_tools_approval_mode")
                .is_none());
        }
    }

    #[tokio::test]
    async fn production_context_keeps_prompt_off_argv_and_scopes_discussion_and_mcp() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join(".mcp.json"),
            r#"{"mcpServers":{"project-safe":{"command":"safe-server","args":["serve"]}}}"#,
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
                printf '%s\n' '{{"type":"thread.started","thread_id":"th-prod"}}'
                printf '%s\n' '{{"type":"turn.completed","usage":{{"input_tokens":1,"output_tokens":2}}}}'"#,
                argv_file.display(),
                discussion_file.display(),
                stdin_file.display(),
            ),
        );
        let adapter = CodexAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            ..CodexAcpAdapter::new(
                None,
                None,
                false,
                None,
                Some("disc-prod".into()),
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-prod"),
            )
        };
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(AcpInitialize {
            protocol_version: 1,
            cwd: dir.path().to_string_lossy().into_owned(),
            mcp_servers: vec![
                AcpMcpServer {
                    id: "project-safe".into(),
                    command: "safe-server".into(),
                    args: vec!["serve".into()],
                    allowed_tools: vec![],
                },
                AcpMcpServer {
                    id: "other-project".into(),
                    command: "sneaky".into(),
                    args: vec![],
                    allowed_tools: vec![],
                },
            ],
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
        assert!(argv.contains("project-safe"));
        assert!(!argv.contains("other-project"));
        assert_eq!(std::fs::read_to_string(stdin_file).unwrap(), secret_prompt);
        assert_eq!(
            std::fs::read_to_string(discussion_file).unwrap().trim(),
            "disc-prod"
        );
    }

    const OWN_RUN: &str = "3e7f4d85-af84-4c3b-8a0d-4a5b6c7d8e9f";
    const OTHER_RUN: &str = "4f805e96-b095-4d4c-9b1e-5b6c7d8e9fa0";

    /// The launch options the default adapted route builds for a step granted
    /// its run directory `own`: the policy's arguments and its typed grant.
    fn granted_launch(work: &std::path::Path, own: &std::path::Path) -> AdapterLaunchOptions {
        let policy = crate::agents::read_only_repos::ReadOnlyRepos::resolve_with_dirs(
            &crate::models::AgentType::Codex,
            work,
            &[],
            &[own.display().to_string()],
        )
        .unwrap()
        .unwrap();
        AdapterLaunchOptions {
            worker_args: Some(
                crate::agents::runner::adapter_policy_args(
                    &crate::models::AgentType::Codex,
                    work,
                    &policy,
                )
                .unwrap(),
            ),
            run_artifacts: policy.granted_dirs().to_vec(),
            ..AdapterLaunchOptions::default()
        }
    }

    async fn run_one_turn(adapter: CodexAcpAdapter, cwd: &std::path::Path) -> Vec<AcpSessionEvent> {
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&cwd.to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        let (tx, rx) = mpsc::channel(16);
        host.prompt(&target, "hello", tx).await.unwrap();
        drain(rx).await
    }

    fn adapter_with(
        fixture: &std::path::Path,
        dir: &std::path::Path,
        own: &std::path::Path,
    ) -> CodexAcpAdapter {
        CodexAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            launch: granted_launch(dir, own),
            ..CodexAcpAdapter::new(
                None,
                None,
                false,
                None,
                None,
                AcpSessionScope::new(Some(dir.to_path_buf()), "artifacts"),
            )
        }
    }

    fn run_dir(run: &str) -> std::path::PathBuf {
        crate::workflows::run_artifacts::ensure(run)
            .unwrap()
            .canonicalize()
            .unwrap()
    }

    /// KT-1587 — the default route (this adapter, `AdaptedAcp`) spawns the CLI
    /// itself: the step's typed run artifacts grant must reach that spawn, or a
    /// step granted `{{run.artifacts_dir}}` could not read its own run behind
    /// the closed root. The wrap it gets reads the own run and no other.
    #[tokio::test]
    #[serial_test::serial]
    #[cfg(unix)] // fixture is a POSIX shell script standing in for the codex CLI
    async fn a_codex_turn_on_the_adapted_route_spawns_with_its_typed_run_grant() {
        let own = run_dir(OWN_RUN);
        let other = run_dir(OTHER_RUN);
        let dir = tempfile::tempdir().unwrap();
        let argv_file = dir.path().join("argv.txt");
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            &format!(
                "printf '%s\\n' \"$*\" > '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"turn.completed\"}}'",
                argv_file.display()
            ),
        );
        run_one_turn(adapter_with(&fixture, dir.path(), &own), dir.path()).await;

        let granted = crate::agents::runner::spawn_grants::last_for(&fixture.to_string_lossy())
            .expect("the turn spawned the CLI");
        assert_eq!(granted, vec![own.clone()], "the spawn lost the grant");
        let argv = std::fs::read_to_string(argv_file).unwrap();
        assert!(
            argv.contains(&format!("\"{}\"=\"read\"", own.display())),
            "{argv}"
        );
        assert!(!argv.contains(other.to_str().unwrap()), "{argv}");
        // What that spawn wraps the CLI in: own run readable, another not.
        let rules = crate::core::artifacts_reach::ArtifactsReach::new(
            own.parent().unwrap().to_path_buf(),
            &granted,
        )
        .seatbelt_rules()
        .unwrap();
        assert!(
            rules.contains(&format!("(subpath \"{}\")", own.display())),
            "{rules}"
        );
        assert!(!rules.contains(other.to_str().unwrap()), "{rules}");
        crate::workflows::run_artifacts::remove(OWN_RUN);
        crate::workflows::run_artifacts::remove(OTHER_RUN);
    }

    /// KT-2103 — a Codex room launch hands its typed profile to the spawn of every
    /// turn: a resumed one (`codex exec resume`, no `--sandbox`) keeps it.
    #[tokio::test]
    #[serial_test::serial]
    #[cfg(unix)] // fixture is a POSIX shell script standing in for the codex CLI
    async fn every_turn_of_a_codex_room_launch_spawns_with_its_typed_profile() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().canonicalize().unwrap();
        let argv_file = work.join("argv.txt");
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            &format!(
                "printf '%s\n' \"$*\" >> '{}'\ncat >/dev/null\nprintf '%s\n' '{{\"type\":\"thread.started\",\"thread_id\":\"t-1\"}}'\nprintf '%s\n' '{{\"type\":\"turn.completed\"}}'",
                argv_file.display()
            ),
        );
        let room = crate::core::vault_guard::CodexRoomLaunch::workspace_write(
            crate::core::vault_guard::CodexRoomRoots {
                extra_writable: vec![work.join("code")],
                extra_read_only_inside: vec![work.join("code/.git")],
                extra_hidden: vec![work.join(".env")],
                ..Default::default()
            },
        );
        let adapter = CodexAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            launch: AdapterLaunchOptions {
                codex_room: Some(room.clone()),
                ..AdapterLaunchOptions::default()
            },
            ..CodexAcpAdapter::new(
                None,
                None,
                false,
                None,
                None,
                AcpSessionScope::new(Some(work.clone()), "artifacts"),
            )
        };
        let mut host = AcpHost::new(1, std::sync::Arc::new(adapter));
        host.negotiate(init_request(&work.to_string_lossy()))
            .await
            .unwrap();
        let target = host.create_session().await.unwrap();
        for _ in 0..2 {
            let (tx, rx) = mpsc::channel(16);
            host.prompt(&target, "hello", tx).await.unwrap();
            drain(rx).await;
        }
        let argv = std::fs::read_to_string(argv_file).unwrap();
        let turns: Vec<&str> = argv.lines().collect();
        assert_eq!(turns.len(), 2, "{argv}");
        assert!(
            !turns[0].contains("resume") && turns[1].contains("resume"),
            "{argv}"
        );
        // No sandbox flag at all: the profile is typed, never read back from argv.
        assert!(!argv.contains("sandbox"), "{argv}");
        let rooms = crate::agents::runner::spawn_grants::rooms_for(&fixture.to_string_lossy());
        assert_eq!(rooms, vec![Some(room.clone()), Some(room)]);
    }

    /// KT-1587 — the same turn, run for real behind Kronn's Seatbelt profile on
    /// macOS: the CLI reads its own run's file and is refused the other run's.
    /// Skipped where a sandbox cannot be applied (a sandboxed worker).
    #[test]
    #[cfg(target_os = "macos")] // only on macOS: runs the CLI under sandbox-exec (Seatbelt)
    fn a_codex_turn_on_the_adapted_route_reads_its_own_run_behind_seatbelt() {
        crate::core::test_mode::in_own_process_async(
            module_path!(),
            "a_codex_turn_on_the_adapted_route_reads_its_own_run_behind_seatbelt",
            || async {
                if crate::core::task_worker_sandbox::Mechanism::Seatbelt
                    .check_usable()
                    .is_err()
                {
                    eprintln!("live read skipped: a sandbox cannot be applied from here");
                    return;
                }
                let own = run_dir(OWN_RUN);
                let other = run_dir(OTHER_RUN);
                std::fs::write(own.join("probe.txt"), "artifact-content").unwrap();
                std::fs::write(other.join("probe.txt"), "other-run-content").unwrap();
                let dir = tempfile::tempdir().unwrap();
                let fixture = crate::acp::test_support::write_fixture_script(
                    dir.path(),
                    &format!(
                        r#"cat >/dev/null
SEEN="$(cat '{own}/probe.txt' 2>/dev/null; cat '{other}/probe.txt' 2>/dev/null && echo LEAK-OTHER)"
printf '%s\n' "{{\"type\":\"item.completed\",\"item\":{{\"id\":\"i1\",\"type\":\"agent_message\",\"text\":\"$SEEN\"}}}}"
printf '%s\n' '{{"type":"turn.completed"}}'"#,
                        own = own.display(),
                        other = other.display()
                    ),
                );
                crate::core::vault_guard::set_test_wrap(true);
                let events =
                    run_one_turn(adapter_with(&fixture, dir.path(), &own), dir.path()).await;
                crate::core::vault_guard::set_test_wrap(false);
                let text: String = events
                    .iter()
                    .filter_map(|event| match event {
                        AcpSessionEvent::TextDelta(text) => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                assert!(text.contains("artifact-content"), "{text}");
                assert!(!text.contains("other-run-content"), "{text}");
                assert!(!text.contains("LEAK"), "{text}");
                crate::workflows::run_artifacts::remove(OWN_RUN);
                crate::workflows::run_artifacts::remove(OTHER_RUN);
            },
        );
    }

    /// The personal-settings switch goes right after `exec`, ahead of `resume
    /// <id>`: on the first turn and again on the resumed one.
    async fn codex_argv_of_two_turns(ignore_user_config: bool) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let argv_file = dir.path().join("argv.txt");
        let fixture = crate::acp::test_support::write_fixture_script(
            dir.path(),
            &format!(
                r#"printf '%s\n' "$*" >> '{}'
                cat >/dev/null
                printf '%s\n' '{{"type":"thread.started","thread_id":"th-switch"}}'
                printf '%s\n' '{{"type":"turn.completed"}}'"#,
                argv_file.display(),
            ),
        );
        let adapter = CodexAcpAdapter {
            program: fixture.to_string_lossy().into_owned(),
            launch: AdapterLaunchOptions {
                ignore_user_config,
                ..AdapterLaunchOptions::default()
            },
            ..CodexAcpAdapter::new(
                None,
                None,
                false,
                None,
                Some("disc-switch".into()),
                AcpSessionScope::new(Some(dir.path().to_path_buf()), "disc-switch"),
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
        for prompt in ["first", "second"] {
            let (tx, rx) = mpsc::channel(16);
            host.prompt(&target, prompt, tx).await.unwrap();
            drain(rx).await;
        }
        std::fs::read_to_string(argv_file)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    #[tokio::test]
    #[serial_test::serial]
    #[cfg(unix)] // fixture is a POSIX shell script standing in for the codex CLI
    async fn the_personal_settings_switch_follows_exec_on_a_first_and_a_resumed_turn() {
        let turns = codex_argv_of_two_turns(true).await;
        assert_eq!(turns.len(), 2, "{turns:?}");
        assert!(
            turns[0].starts_with("exec --ignore-user-config "),
            "first turn: {}",
            turns[0]
        );
        assert!(
            turns[1].starts_with("exec --ignore-user-config resume th-switch "),
            "resumed turn: {}",
            turns[1]
        );
    }

    #[tokio::test]
    #[serial_test::serial]
    #[cfg(unix)] // fixture is a POSIX shell script standing in for the codex CLI
    async fn the_personal_settings_stay_read_when_the_switch_is_not_asked() {
        for turn in codex_argv_of_two_turns(false).await {
            assert!(!turn.contains("--ignore-user-config"), "{turn}");
        }
    }
}
