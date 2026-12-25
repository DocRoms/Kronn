//! Scoped, audited, deny-by-default broker for ACP client-side requests.
//!
//! One broker type backs two different enforcement mechanisms because the
//! transports it serves are structurally different:
//! - Native ACP agents (`AcpJsonRpcTransport`) can call back into Kronn live,
//!   over the JSON-RPC channel, mid-session (`session/request_permission`,
//!   `fs/*`, `terminal/*`). The dispatcher consults the broker per request.
//! - The Codex/Claude adapters wrap non-interactive CLIs with no live
//!   callback (verified: neither `codex exec` nor `claude --print` exposes a
//!   permission-prompt callback flag). The broker's decision is computed once
//!   per session and translated into static CLI flags instead.
//!
//! Both paths share the same policy (`full_access` gate) and the same audit
//! trail shape, so "one broker" is true of the decision logic even though the
//! wire mechanism differs.

use super::secret_files::is_secret_path;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// JSON-RPC 2.0 reserves -32000..-32099 for implementation-defined server
/// errors. Kronn has not bound a scoped executor for `fs/*`/`terminal/*`
/// (ADR-003): every such request is refused with this code rather than
/// silently granted.
pub const ACP_CAPABILITY_NOT_GRANTED: i64 = -32001;
/// Standard JSON-RPC 2.0 "Method not found".
pub const ACP_METHOD_NOT_FOUND: i64 = -32601;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcpPermissionVerdict {
    Allow,
    Deny,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcpAuditEntry {
    pub method: String,
    pub verdict: AcpPermissionVerdict,
    pub reason: String,
    /// Correlates this entry back to one ACP session — a discussion id when
    /// known, else a caller-supplied label. `"unscoped"` for a broker built
    /// with [`AcpPermissionBroker::new`] (no [`AcpSessionScope`]), which is
    /// never true in production (every real transport now scopes its
    /// broker) but keeps existing unit tests and call sites compiling
    /// (KT-542 review: audit entries must be correlable across sessions).
    pub session: String,
    pub protocol_session_id: Option<String>,
    pub server: Option<String>,
    pub tool: Option<String>,
    pub locations: Vec<String>,
}

/// Label the runner gives a session that serves no discussion.
pub const UNBOUND_SESSION_LABEL: &str = "unbound-discussion";

/// Project/session scope a broker enforces on top of the `full_access` gate.
/// Two independent, defense-in-depth checks key off this:
/// - [`AcpPermissionBroker::authorize_mcp_servers`] re-derives the project's
///   OWN authorized server set from `project_root` rather than trusting the
///   caller's candidate list, and drops anything not in it.
/// - [`AcpPermissionBroker::decide_tool_call_permission`] denies a `read`/
///   `search`/`think`/`fetch` tool call whose reported `locations` escape
///   `project_root`, even under `full_access` — `full_access` broadens which
///   OPERATIONS inside the session's roots; which locations it may touch is
///   [`BrokerRoots`]'s call (KT-2103), and an `Unlimited` session (Accès
///   complet) still never reaches Kronn's data, a secret file or what Git and
///   the agents' settings run from.
#[derive(Debug, Clone)]
pub struct AcpSessionScope {
    /// The project this session is bound to: the MCP authorisation key. `None`
    /// disables path scoping (e.g. a global, non-project-bound discussion).
    pub project_root: Option<PathBuf>,
    /// Which locations the session may touch.
    pub roots: BrokerRoots,
    /// Opaque, non-secret label correlating every audit entry from this
    /// broker back to one session (a discussion id, when known).
    pub session_label: String,
}

pub use crate::agents::read_only_repos::BrokerRoot;

/// Where a native session may read and write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokerRoots {
    /// Only inside these roots (Standard, Confiance).
    Within(Vec<BrokerRoot>),
    /// Anywhere (Accès complet), except what [`AcpPermissionBroker`] always
    /// closes. The roots are those the room knows: their hooks stay closed.
    Unlimited(Vec<BrokerRoot>),
}

impl AcpSessionScope {
    /// The session's own project, writable, is its only root.
    pub fn new(project_root: Option<PathBuf>, session_label: impl Into<String>) -> Self {
        let roots = BrokerRoots::Within(
            project_root
                .as_deref()
                .and_then(|root| root.canonicalize().ok())
                .map(|path| BrokerRoot::new(path, true, true))
                .into_iter()
                .collect(),
        );
        Self {
            project_root,
            roots,
            session_label: session_label.into(),
        }
    }

    pub(crate) fn with_roots(mut self, roots: BrokerRoots) -> Self {
        self.roots = roots;
        self
    }
}

/// Static CLI policy for a direct-CLI adapter session (Codex/Claude), as
/// computed once by the broker from the same `full_access` gate the live
/// dispatcher path uses. `None` means "the runtime's own default applies" —
/// deny-by-default is expressed by omitting a bypass flag, not by adding one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcpSessionPolicy {
    /// Claude Code: pass `--dangerously-skip-permissions` when true.
    pub claude_skip_permissions: bool,
    /// Codex: `-s <value>` sandbox override. `None` keeps Codex's own default
    /// (read-only) rather than asserting a flag Kronn cannot justify.
    pub codex_sandbox: Option<&'static str>,
}

/// Scoped decision-maker for one ACP session. Every decision — live or
/// pre-session — is recorded in `audit_log` with a normalized, actionable
/// reason so operators can see exactly why a request was allowed or refused.
pub struct AcpPermissionBroker {
    full_access: bool,
    scope: Option<AcpSessionScope>,
    protocol_session_id: Mutex<Option<String>>,
    authorized_tools: Mutex<BTreeMap<String, BTreeSet<String>>>,
    /// The id the runtime registered Kronn's own bridge under (unique per
    /// launch for native runtimes, so no other config can claim it).
    trusted_bridge: Mutex<Option<String>>,
    /// `rawInput.{server,tool}` is the tool's own arguments on every native
    /// runtime Kronn drives (model-written): trusted only when opted in.
    raw_input_identity: AtomicBool,
    /// What the runtime itself reported of a call in a `session/update`
    /// (`_meta`, `locations`), by call id: trusted only when opted in.
    runtime_calls: Mutex<Option<VecDeque<RuntimeCall>>>,
    audit_log: Mutex<Vec<AcpAuditEntry>>,
    /// KT-2479 — the session's refused tool calls, each once: an agent can end
    /// its turn on a refusal it never mentions.
    denials: Mutex<Vec<String>>,
}

/// The distinct refusals a session keeps for its run's result.
const DENIALS_KEPT: usize = 8;
/// A refusal names a runtime-reported tool: bounded in the run's result.
const DENIAL_SUMMARY_MAX_CHARS: usize = 400;

/// A call as the runtime announced it, before asking to run it.
#[derive(Debug, Clone, PartialEq)]
struct RuntimeCall {
    id: String,
    tool: RuntimeTool,
}

#[derive(Debug, Clone, PartialEq)]
enum RuntimeTool {
    Known {
        name: String,
        effect: Option<OwnEffect>,
        /// Every path announced for the call; `None` once one is unreadable.
        locations: Option<Vec<String>>,
    },
    /// The id was reported for two tools: it identifies nothing.
    Ambiguous,
}

/// What a tool of the runtime itself does; an MCP tool has none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OwnEffect {
    Read,
    Search,
    Change,
    Command,
}

impl OwnEffect {
    /// Vibe's `_meta.effect_kind`. Any other kind keeps the unidentified path.
    fn parse(value: &str) -> Option<Self> {
        match value {
            "file_read" => Some(Self::Read),
            "file_search" => Some(Self::Search),
            "file_edit" | "file_write" => Some(Self::Change),
            "shell" | "process" => Some(Self::Command),
            _ => None,
        }
    }

    /// Whether a request that names `kind` asks for this effect.
    fn agrees_with(self, kind: &str) -> bool {
        match kind {
            "other" => true,
            "delete" | "move" => self == Self::Change,
            kind => kind == self.kind(),
        }
    }

    fn kind(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Search => "search",
            Self::Change => "edit",
            Self::Command => "execute",
        }
    }
}

/// Calls remembered from the runtime's own announcements.
const RUNTIME_CALL_CAPACITY: usize = 256;
/// Paths remembered for one of them.
const RUNTIME_CALL_PATHS: usize = 64;

/// Why a tool call was refused, worded for the agent that made it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Refusal {
    ForeignSession,
    SecretFile,
    BridgeToolNotGranted,
    UndeclaredServer,
    OutsideProject,
    Unidentified,
    NoFullAccess,
    ReadOnlyRoot,
    ClosedPath,
    KronnData,
}

impl AcpPermissionBroker {
    pub fn new(full_access: bool) -> Self {
        Self {
            full_access,
            scope: None,
            protocol_session_id: Mutex::new(None),
            authorized_tools: Mutex::new(BTreeMap::new()),
            trusted_bridge: Mutex::new(None),
            raw_input_identity: AtomicBool::new(false),
            runtime_calls: Mutex::new(None),
            audit_log: Mutex::new(Vec::new()),
            denials: Mutex::new(Vec::new()),
        }
    }

    /// A broker bound to a project/session scope (KT-542 review). Every real
    /// transport (native ACP, the Codex adapter, the Claude adapter)
    /// constructs its broker this way; `new` remains for callers/tests with
    /// no project to scope to.
    pub fn scoped(full_access: bool, scope: AcpSessionScope) -> Self {
        Self {
            full_access,
            scope: Some(scope),
            protocol_session_id: Mutex::new(None),
            authorized_tools: Mutex::new(BTreeMap::new()),
            trusted_bridge: Mutex::new(None),
            raw_input_identity: AtomicBool::new(false),
            runtime_calls: Mutex::new(None),
            audit_log: Mutex::new(Vec::new()),
            denials: Mutex::new(Vec::new()),
        }
    }

    pub fn full_access(&self) -> bool {
        self.full_access
    }

    fn session_label(&self) -> &str {
        self.scope
            .as_ref()
            .map(|scope| scope.session_label.as_str())
            .unwrap_or("unscoped")
    }

    /// The tool calls refused so far, worded for the run's reader, in order.
    pub fn denials(&self) -> Vec<String> {
        self.denials
            .lock()
            .expect("ACP permission broker denials mutex poisoned")
            .clone()
    }

    /// Full audit trail recorded so far, in decision order.
    pub fn audit_log(&self) -> Vec<AcpAuditEntry> {
        self.audit_log
            .lock()
            .expect("ACP permission broker audit log mutex poisoned")
            .clone()
    }

    fn record(&self, method: &str, verdict: AcpPermissionVerdict, reason: String) {
        self.record_context(method, verdict, reason, None, None, Vec::new());
    }

    fn record_context(
        &self,
        method: &str,
        verdict: AcpPermissionVerdict,
        reason: String,
        server: Option<String>,
        tool: Option<String>,
        locations: Vec<String>,
    ) {
        let session = self.session_label().to_owned();
        let protocol_session_id = self
            .protocol_session_id
            .lock()
            .expect("ACP protocol-session mutex poisoned")
            .clone();
        tracing::info!(
            method,
            session = %session,
            protocol_session_id = protocol_session_id.as_deref().unwrap_or("unbound"),
            server = server.as_deref().unwrap_or("none"),
            tool = tool.as_deref().unwrap_or("none"),
            verdict = if verdict == AcpPermissionVerdict::Allow { "allow" } else { "deny" },
            reason = %reason,
            "ACP permission decision"
        );
        self.audit_log
            .lock()
            .expect("ACP permission broker audit log mutex poisoned")
            .push(AcpAuditEntry {
                method: method.to_owned(),
                verdict,
                reason,
                session,
                protocol_session_id,
                server,
                tool,
                locations,
            });
    }

    pub(crate) fn bind_protocol_session(&self, session_id: &str) -> Result<(), String> {
        let session_id = session_id.trim();
        if session_id.is_empty()
            || session_id.len() > 512
            || session_id.chars().any(char::is_control)
        {
            return Err("invalid ACP protocol session id".to_string());
        }
        *self
            .protocol_session_id
            .lock()
            .expect("ACP protocol-session mutex poisoned") = Some(session_id.to_owned());
        Ok(())
    }

    /// An audit step's session: its project is being audited and it serves no
    /// discussion (the runner labels such a session `unbound-discussion`). A
    /// room participant on the same project keeps its tools during an audit.
    fn is_audit_session(&self) -> bool {
        self.scope.as_ref().is_some_and(|scope| {
            scope.session_label == UNBOUND_SESSION_LABEL
                && scope
                    .project_root
                    .as_deref()
                    .is_some_and(crate::core::audit_mcp_filter::audit_in_progress)
        })
    }

    /// Whether the audit rule (`core::audit_mcp_filter::AUDIT_MCP_EXCLUDED`)
    /// withholds `server_id` from this session. A withheld server is recorded
    /// as an explicit refusal, never silently missing.
    pub(crate) fn audit_excludes(&self, server_id: &str) -> bool {
        let excluded = self.is_audit_session()
            && crate::core::audit_mcp_filter::excluded_from_audit(server_id);
        if excluded {
            self.record_context(
                "mcp/authorize_server",
                AcpPermissionVerdict::Deny,
                "excluded from audits by the audit MCP rule".to_owned(),
                Some(server_id.to_owned()),
                None,
                Vec::new(),
            );
        }
        excluded
    }

    /// `servers` without those the audit rule withholds from this session.
    pub(crate) fn without_audit_excluded(
        &self,
        servers: Vec<super::AcpMcpServer>,
    ) -> Vec<super::AcpMcpServer> {
        servers
            .into_iter()
            .filter(|server| !self.audit_excludes(&server.id))
            .collect()
    }

    /// Reconstruct candidates from this session's canonical project registry.
    /// Matching an id is insufficient: a caller could attach another command
    /// or arguments to an authorized name. Only an exact candidate match is
    /// retained, and the returned value is the independently reconstructed
    /// canonical declaration rather than caller-owned data.
    pub(crate) fn authorize_mcp_servers(
        &self,
        candidates: Vec<super::AcpMcpServer>,
    ) -> Vec<super::AcpMcpServer> {
        let candidates = self.without_audit_excluded(candidates);
        let Some(scope) = self.scope.as_ref() else {
            self.register_authorized_servers(&candidates);
            return candidates;
        };
        let Some(root) = scope.project_root.as_deref() else {
            for server in candidates {
                self.record_context(
                    "mcp/authorize_server",
                    AcpPermissionVerdict::Deny,
                    "project-less session cannot receive a project MCP server".to_owned(),
                    Some(server.id),
                    None,
                    Vec::new(),
                );
            }
            return Vec::new();
        };
        let canonical: BTreeMap<String, super::AcpMcpServer> =
            crate::core::mcp_scanner::read_mcp_json(&root.to_string_lossy())
                .map(|file| {
                    file.mcp_servers
                        .into_iter()
                        .filter_map(|(id, entry)| {
                            let command = entry.command.clone()?;
                            // Only command and args are compared and passed on:
                            // env values never leave the adapter that owns them.
                            (!command.trim().is_empty()
                                && !entry
                                    .args
                                    .as_deref()
                                    .is_some_and(crate::core::mcp_scanner::mcp_args_carry_secret))
                            .then_some((
                                id.clone(),
                                super::AcpMcpServer {
                                    id,
                                    command,
                                    args: entry.args.unwrap_or_default(),
                                    allowed_tools: Vec::new(),
                                },
                            ))
                        })
                        .collect()
                })
                .unwrap_or_default();
        let mut authorized = Vec::new();
        for candidate in candidates {
            match canonical.get(&candidate.id) {
                Some(server) if server == &candidate => authorized.push(server.clone()),
                Some(_) => self.record_context(
                    "mcp/authorize_server",
                    AcpPermissionVerdict::Deny,
                    "candidate declaration differs from the canonical project server".to_owned(),
                    Some(candidate.id),
                    None,
                    Vec::new(),
                ),
                None => self.record_context(
                    "mcp/authorize_server",
                    AcpPermissionVerdict::Deny,
                    format!(
                        "server is not authorized by project registry {}",
                        root.display()
                    ),
                    Some(candidate.id),
                    None,
                    Vec::new(),
                ),
            }
        }
        self.register_authorized_servers(&authorized);
        authorized
    }

    /// Trust `rawInput.{server,tool}` as a tool identity. No runtime Kronn
    /// drives over live ACP writes its own metadata there (Copilot and Vibe put
    /// the model's arguments), so no production transport calls this.
    pub fn identify_tools_by_raw_input(&self) {
        self.raw_input_identity.store(true, Ordering::Relaxed);
    }

    /// Trust what the runtime reports of a call in `session/update`:
    /// `_meta.tool_name` (Vibe: `<group>.<tool>`, resolved from its own MCP
    /// registry), `_meta.effect_kind` and `locations`, never its title or raw
    /// arguments. Only Vibe's transport opts in.
    pub(crate) fn identify_tools_by_runtime_name(&self) {
        *self
            .runtime_calls
            .lock()
            .expect("ACP runtime-calls mutex poisoned") = Some(VecDeque::new());
    }

    /// Remember the runtime's tool name for a call of this session. A call id
    /// reported under two names identifies nothing.
    pub(crate) fn observe_session_update(&self, message: &Value) {
        let mut guard = self
            .runtime_calls
            .lock()
            .expect("ACP runtime-calls mutex poisoned");
        let Some(calls) = guard.as_mut() else {
            return;
        };
        if message.get("method").and_then(Value::as_str) != Some("session/update") {
            return;
        }
        let Some(params) = message.get("params") else {
            return;
        };
        if !self.protocol_session_matches(params.get("sessionId").and_then(Value::as_str)) {
            return;
        }
        let update = params.get("update");
        let field = |value: Option<&Value>| {
            value
                .and_then(Value::as_str)
                .filter(|text| {
                    !text.is_empty() && text.len() <= 256 && !text.chars().any(char::is_control)
                })
                .map(str::to_owned)
        };
        let Some(id) = field(update.and_then(|update| update.get("toolCallId"))) else {
            return;
        };
        let named = update.and_then(|update| update.pointer("/_meta/tool_name"));
        let effect_kind = update.and_then(|update| update.pointer("/_meta/effect_kind"));
        let effect = field(effect_kind).and_then(|kind| OwnEffect::parse(&kind));
        let announced = match update.and_then(|update| update.get("locations")) {
            None | Some(Value::Null) => Some(Vec::new()),
            Some(Value::Array(paths)) if paths.is_empty() => Some(Vec::new()),
            Some(_) => tool_locations(update),
        };
        let name = field(named);
        if let Some(call) = calls.iter_mut().find(|call| call.id == id) {
            // A later update may leave the name or the effect out, never change it.
            let same = |known: &String, known_effect: &Option<OwnEffect>| {
                (named.is_none() || name.as_ref() == Some(known))
                    && (effect_kind.is_none() || effect == *known_effect)
            };
            match &mut call.tool {
                RuntimeTool::Known {
                    name: known,
                    effect: known_effect,
                    locations,
                } if same(known, known_effect) => {
                    *locations = locations
                        .take()
                        .zip(announced)
                        .and_then(|(all, more)| with_paths(all, more));
                }
                tool => *tool = RuntimeTool::Ambiguous,
            }
            return;
        }
        let Some(name) = name else {
            return;
        };
        let announced = announced.filter(|paths| paths.len() <= RUNTIME_CALL_PATHS);
        if calls.len() == RUNTIME_CALL_CAPACITY {
            calls.pop_front();
        }
        calls.push_back(RuntimeCall {
            id,
            tool: RuntimeTool::Known {
                name,
                effect,
                locations: announced,
            },
        });
    }

    fn runtime_tool(&self, tool_call: Option<&Value>) -> Option<RuntimeTool> {
        let id = tool_call?.get("toolCallId")?.as_str()?;
        self.runtime_calls
            .lock()
            .expect("ACP runtime-calls mutex poisoned")
            .as_ref()?
            .iter()
            .find(|call| call.id == id)
            .map(|call| call.tool.clone())
    }

    /// Accès complet: a command may run anywhere the system lets the agent go.
    fn commands_are_open(&self) -> bool {
        self.full_access
            && self
                .scope
                .as_ref()
                .is_none_or(|scope| matches!(scope.roots, BrokerRoots::Unlimited(_)))
    }

    /// `(bridge, tool)` when the runtime name is a tool of the registered
    /// bridge: Vibe publishes server `s` as group `mcp_<s normalized>`, and
    /// gives colliding names a digest suffix, so an exact group is one server.
    fn bridge_tool_from_runtime_name(&self, name: &str) -> Option<(String, String)> {
        let bridge = self
            .trusted_bridge
            .lock()
            .expect("ACP trusted-bridge mutex poisoned")
            .clone()?;
        let (group, tool) = name.split_once('.')?;
        let identifier = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '$';
        let expected: String = bridge
            .chars()
            .map(|c| if identifier(c) { c } else { '_' })
            .collect();
        (group == format!("mcp_{expected}") && !tool.is_empty() && tool.chars().all(identifier))
            .then(|| (bridge, tool.to_owned()))
    }

    /// Register Kronn's own bridge, under the exact id this session declares it
    /// with. Only the runtime calls this, for the server it rebuilt itself.
    pub(crate) fn register_trusted_mcp_server(&self, server: &super::AcpMcpServer) {
        self.register_authorized_servers(std::slice::from_ref(server));
        *self
            .trusted_bridge
            .lock()
            .expect("ACP trusted-bridge mutex poisoned") = Some(server.id.clone());
    }

    fn register_authorized_servers(&self, servers: &[super::AcpMcpServer]) {
        let mut authorized = self
            .authorized_tools
            .lock()
            .expect("ACP authorized-tools mutex poisoned");
        for server in servers {
            authorized.insert(
                server.id.clone(),
                server.allowed_tools.iter().cloned().collect(),
            );
        }
    }

    /// Decide a live `session/request_permission` request. Deny-by-default:
    /// only conservative, non-mutating tool-call kinds (`read`, `search`,
    /// `think`, `fetch`) are auto-approved without `full_access`; everything
    /// else (`edit`, `delete`, `move`, `execute`, `other`, or an absent/
    /// unrecognized kind) is refused. Returns the exact ACP v1 result shape:
    /// `{"outcome": {"outcome": "selected", "optionId": ...}}` when the agent
    /// offered a matching option, `{"outcome": {"outcome": "cancelled"}}`
    /// otherwise — never Kronn's own ad hoc shape.
    ///
    /// An MCP call is identified by `rawInput.{server,tool}` or by the
    /// runtime's own tool name only where opted in (`identify_tools_by_*`);
    /// only the runtime-registered bridge is allowed without `full_access`.
    /// The title is never an identity: it can be model text. Native runtimes
    /// run only with `full_access`.
    pub fn decide_tool_call_permission(&self, method: &str, params: &Value) -> Value {
        self.decide(method, params).0
    }

    /// The live answer to `session/request_permission`: the decision, plus on
    /// a refusal the reason in `_meta.kronn.refusal` (ACP's extension field),
    /// so a runtime that relays it lets the agent see why and what to change.
    pub(crate) fn permission_response(&self, method: &str, params: &Value) -> Value {
        let (mut response, refusal) = self.decide(method, params);
        if let Some(refusal) = refusal {
            response["_meta"] = json!({"kronn": {"refusal": refusal}});
        }
        response
    }

    fn decide(&self, method: &str, params: &Value) -> (Value, Option<String>) {
        tracing::trace!(shape = %value_shape(params, 0), "ACP permission request shape");
        let tool_call = params.get("toolCall");
        let asked_kind = tool_call
            .and_then(|tool_call| tool_call.get("kind"))
            .and_then(Value::as_str);
        // Vibe announces a call, then asks for it by its id alone. Whatever the
        // request does repeat must agree with the announcement.
        let (runtime_name, own_effect, parsed_locations, contradictory) =
            match self.runtime_tool(tool_call) {
                Some(RuntimeTool::Known {
                    name,
                    effect,
                    locations,
                }) => {
                    let locations = every_location(locations, tool_call);
                    let contradictory = locations.is_none()
                        || effect
                            .zip(asked_kind)
                            .is_some_and(|(effect, kind)| !effect.agrees_with(kind));
                    let locations = locations.filter(|locations| !locations.is_empty());
                    (Some(name), effect, locations, contradictory)
                }
                Some(RuntimeTool::Ambiguous) => (None, None, tool_locations(tool_call), true),
                None => (None, None, tool_locations(tool_call), false),
            };
        // Without a known effect, announced paths can only close a call: they
        // are checked, and never identify it.
        let identified_by_paths = own_effect.is_some() || tool_locations(tool_call).is_some();
        let kind = own_effect.map(OwnEffect::kind).or(asked_kind);
        let safe_kind = matches!(
            kind,
            Some("read") | Some("search") | Some("think") | Some("fetch")
        );
        let request_session = params.get("sessionId").and_then(Value::as_str);
        let session_matches = self.protocol_session_matches(request_session);
        let (mut server, mut tool) = if self.raw_input_identity.load(Ordering::Relaxed) {
            tool_identity(tool_call)
        } else {
            (None, None)
        };
        let mut identity = if server.is_some() || tool.is_some() {
            " identity=raw_input"
        } else {
            ""
        };
        // Only a name resolving to the bridge becomes an identity: any other
        // tool keeps the unidentified path and its policy.
        if server.is_none() && tool.is_none() {
            if let Some((bridge, bridge_tool)) = runtime_name
                .as_deref()
                .and_then(|name| self.bridge_tool_from_runtime_name(name))
            {
                server = Some(bridge);
                tool = Some(bridge_tool);
                identity = " identity=runtime_name";
            }
        }
        let tool_scoped = self.tool_identity_is_authorized(server.as_deref(), tool.as_deref());
        // A command says what it runs, not all it touches: its paths, if any,
        // only add to what must be open.
        let command_closed = own_effect == Some(OwnEffect::Command) && !self.commands_are_open();
        let locations = parsed_locations.clone().unwrap_or_default();
        let location_refusal = parsed_locations
            .as_deref()
            .and_then(|locations| self.locations_refusal(locations, !safe_kind).err());
        let locations_scoped = parsed_locations.is_some() && location_refusal.is_none();
        let resource_scoped = if contradictory {
            false
        } else if self.scope.is_none() {
            true
        } else if command_closed {
            false
        } else if server.is_some() || tool.is_some() {
            // An MCP server opens files itself, under its own rules: only a
            // secret file is refused here.
            tool_scoped
        } else if parsed_locations.is_some() {
            locations_scoped && identified_by_paths
        } else {
            own_effect == Some(OwnEffect::Command) || kind == Some("think")
        };
        // A real secret file (`.env`, a key) is never read or written, whatever
        // the access. A versioned template (`.env.dist`) is not one.
        let secret_target = parsed_locations.as_deref().is_some_and(|locations| {
            locations
                .iter()
                .any(|path| self.location_is_secret_here(path))
        });
        // Scope trumps `full_access`: it broadens operations inside the bound
        // project/server only. A missing location and missing server/tool
        // identity is unverifiable and therefore denied.
        let trusted_internal_call =
            tool_scoped && server.is_some() && server == self.trusted_bridge_id();
        let allow = session_matches
            && resource_scoped
            && !secret_target
            && (self.full_access || safe_kind || trusted_internal_call);
        let options = params
            .get("options")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let preferred_kinds: &[&str] = if allow {
            &["allow_once", "allow_always"]
        } else {
            &["reject_once", "reject_always"]
        };
        let selected = pick_option(&options, preferred_kinds);
        let refusal = if allow {
            None
        } else if !session_matches {
            Some(Refusal::ForeignSession)
        } else if secret_target {
            Some(Refusal::SecretFile)
        } else if !resource_scoped {
            Some(if contradictory {
                Refusal::Unidentified
            } else if command_closed {
                Refusal::NoFullAccess
            } else if server.is_some() && server == self.trusted_bridge_id() {
                Refusal::BridgeToolNotGranted
            } else if server.is_some() || tool.is_some() {
                Refusal::UndeclaredServer
            } else if parsed_locations.is_some() {
                location_refusal.unwrap_or(if identified_by_paths {
                    Refusal::OutsideProject
                } else {
                    Refusal::Unidentified
                })
            } else {
                Refusal::Unidentified
            })
        } else {
            Some(Refusal::NoFullAccess)
        };
        let refusal_text = refusal.map(|refusal| {
            let summary = denial_summary(
                refusal,
                kind,
                server.as_deref(),
                tool.as_deref(),
                runtime_name.as_deref(),
            );
            let mut denials = self
                .denials
                .lock()
                .expect("ACP permission broker denials mutex poisoned");
            if denials.len() < DENIALS_KEPT && !denials.contains(&summary) {
                denials.push(summary);
            }
            refusal_message(
                refusal,
                kind,
                server.as_deref(),
                tool.as_deref(),
                runtime_name.as_deref(),
            )
        });
        self.record_context(
            method,
            if allow {
                AcpPermissionVerdict::Allow
            } else {
                AcpPermissionVerdict::Deny
            },
            format!(
                "tool_call kind={}{} full_access={} session_matches={} resource_scoped={} secret_file={} -> {}{}",
                kind.unwrap_or("unspecified"),
                identity,
                self.full_access,
                session_matches,
                resource_scoped,
                secret_target,
                if allow { "allow" } else { "deny" },
                refusal
                    .map(|refusal| format!(" refusal={refusal:?}"))
                    .unwrap_or_default()
            ),
            server,
            tool,
            locations,
        );
        let outcome = match selected {
            Some(option_id) => json!({"outcome": {"outcome": "selected", "optionId": option_id}}),
            None => json!({"outcome": {"outcome": "cancelled"}}),
        };
        (outcome, refusal_text)
    }

    fn trusted_bridge_id(&self) -> Option<String> {
        self.trusted_bridge
            .lock()
            .expect("ACP trusted-bridge mutex poisoned")
            .clone()
    }

    fn protocol_session_matches(&self, received: Option<&str>) -> bool {
        if self.scope.is_none() {
            return true;
        }
        let expected = self
            .protocol_session_id
            .lock()
            .expect("ACP protocol-session mutex poisoned");
        expected
            .as_deref()
            .zip(received)
            .is_some_and(|(expected, received)| expected == received)
    }

    fn tool_identity_is_authorized(&self, server: Option<&str>, tool: Option<&str>) -> bool {
        let (Some(server), Some(tool)) = (server, tool) else {
            return false;
        };
        let authorized = self
            .authorized_tools
            .lock()
            .expect("ACP authorized-tools mutex poisoned");
        authorized.get(server).is_some_and(|tools| {
            !tool.trim().is_empty() && (tools.is_empty() || tools.contains(tool))
        })
    }

    /// Whether every location is one this session may touch for a read (or,
    /// with `write`, for a change), and the refusal when it is not.
    fn locations_refusal(&self, locations: &[String], write: bool) -> Result<(), Refusal> {
        let Some(scope) = self.scope.as_ref() else {
            return Ok(());
        };
        let Some(base) = scope.project_root.as_deref() else {
            return Err(Refusal::OutsideProject);
        };
        if locations.is_empty() {
            return Err(Refusal::OutsideProject);
        }
        let (roots, unlimited) = match &scope.roots {
            BrokerRoots::Within(roots) => (roots, false),
            BrokerRoots::Unlimited(roots) => (roots, true),
        };
        let protected = crate::core::trust_sandbox::protected_dirs();
        for location in locations {
            let raw = Path::new(location);
            let resolved = resolve_location(base, raw).ok_or(Refusal::OutsideProject)?;
            if protected
                .iter()
                .any(|dir| resolved.starts_with(dir) || (write && dir.starts_with(&resolved)))
            {
                return Err(Refusal::KronnData);
            }
            // The deepest root holding the location decides.
            let root = roots
                .iter()
                .filter(|root| resolved.starts_with(&root.path))
                .max_by_key(|root| root.path.components().count());
            let (own, hooks, writable, branch) = match root {
                Some(root) => (
                    root.own,
                    root.hooks.as_slice(),
                    root.writable,
                    root.branch.as_deref(),
                ),
                None if unlimited => (false, &[][..], true, None),
                None => return Err(Refusal::OutsideProject),
            };
            if write && !writable {
                return Err(Refusal::ReadOnlyRoot);
            }
            if write {
                // Outside the known roots, names are read from the repository
                // the location sits in, so a lane under `.kronn/` is not "Kronn's".
                let unknown_root = nearest_repository(&resolved);
                let (root_path, relative) = match root {
                    Some(root) => (root.path.as_path(), resolved.strip_prefix(&root.path)),
                    None => (unknown_root.as_path(), resolved.strip_prefix(&unknown_root)),
                };
                // A repository no root names (Accès complet) has its hooks path read
                // now: at its root, nothing in it is written.
                let unknown_hooks;
                let hooks = match root {
                    Some(_) => hooks,
                    None => match crate::agents::read_only_repos::hooks_inside(&unknown_root) {
                        Some(found) => {
                            unknown_hooks = found;
                            unknown_hooks.as_slice()
                        }
                        None => return Err(Refusal::ClosedPath),
                    },
                };
                let closed = crate::agents::read_only_repos::write_is_closed(
                    root_path,
                    &resolved,
                    relative.unwrap_or(&resolved),
                    own,
                    hooks,
                    branch,
                    unlimited,
                );
                if closed {
                    return Err(Refusal::ClosedPath);
                }
            }
        }
        Ok(())
    }

    /// `fs/read_text_file` / `fs/write_text_file` / `terminal/*`: Kronn has
    /// never advertised these capabilities at `initialize` (empty
    /// `clientCapabilities`), so a conformant agent should not call them. A
    /// non-conformant or defensive one gets a spec-correct JSON-RPC error
    /// (code, message) instead of a fabricated "result" object.
    pub(crate) fn deny_unbound_capability(&self, method: &str) -> (i64, String) {
        let message = format!(
            "Kronn has not bound a scoped executor for '{method}'; this capability is not granted"
        );
        self.record(
            method,
            AcpPermissionVerdict::Deny,
            "capability not advertised at initialize".to_owned(),
        );
        (ACP_CAPABILITY_NOT_GRANTED, message)
    }

    /// Any other incoming client request Kronn does not implement.
    pub(crate) fn deny_unknown_method(&self, method: &str) -> (i64, String) {
        self.record(
            method,
            AcpPermissionVerdict::Deny,
            "method not implemented by Kronn's ACP client".to_owned(),
        );
        (ACP_METHOD_NOT_FOUND, format!("Method not found: {method}"))
    }

    /// Static CLI policy for a Codex/Claude adapter session, computed once
    /// (no live callback exists) and audited exactly like a live decision.
    pub(crate) fn session_policy(&self) -> AcpSessionPolicy {
        let policy = AcpSessionPolicy {
            claude_skip_permissions: self.full_access,
            codex_sandbox: codex_sandbox_for(self.full_access, crate::core::env::is_docker()),
        };
        self.record(
            "session/policy",
            if self.full_access {
                AcpPermissionVerdict::Allow
            } else {
                AcpPermissionVerdict::Deny
            },
            format!(
                "full_access={} -> {}",
                self.full_access,
                if self.full_access {
                    "broadened CLI bypass granted"
                } else if policy.codex_sandbox.is_some() {
                    "restrictive runtime default kept; Codex runs unsandboxed inside the container"
                } else {
                    "restrictive runtime default kept (deny-by-default)"
                }
            ),
        );
        policy
    }
}

/// Codex's bwrap sandbox cannot start inside the Kronn container (no
/// unprivileged user namespaces): every command would fail. There the container
/// and the project's mounts are the boundary, as on the direct CLI path.
fn codex_sandbox_for(full_access: bool, in_container: bool) -> Option<&'static str> {
    (full_access || in_container).then_some("danger-full-access")
}

/// A location names a secret file by its own name or, when it exists, through the
/// file it resolves to: a link called `notes.txt` that points at `.env` is one.
fn location_is_secret(path: &str) -> bool {
    is_secret_path(Path::new(path))
}

impl AcpPermissionBroker {
    /// [`location_is_secret`] with a relative location judged in the session's
    /// project (links followed there), and as the filesystem resolves it.
    fn location_is_secret_here(&self, path: &str) -> bool {
        if location_is_secret(path) {
            return true;
        }
        let Some(base) = self
            .scope
            .as_ref()
            .and_then(|scope| scope.project_root.as_deref())
        else {
            return false;
        };
        let raw = Path::new(path);
        is_secret_path(&base.join(raw))
            || resolve_location(base, raw).is_some_and(|resolved| is_secret_path(&resolved))
    }
}

/// The nearest ancestor that holds a `.git`, else the filesystem root.
fn nearest_repository(path: &Path) -> PathBuf {
    path.ancestors()
        .skip(1)
        .find(|dir| dir.join(".git").symlink_metadata().is_ok())
        .unwrap_or_else(|| Path::new("/"))
        .to_path_buf()
}

/// The location as the filesystem will really reach it: made absolute from
/// `base` (a `..` is refused), then the nearest existing ancestor canonicalised, which
/// catches symlink escapes while still naming a file not created yet below a
/// real directory. Any ambiguity is `None`, which callers refuse.
pub fn resolve_location(base: &Path, candidate: &Path) -> Option<PathBuf> {
    fn normalize(path: &Path) -> PathBuf {
        let mut out = PathBuf::new();
        for component in path.components() {
            match component {
                Component::ParentDir => {
                    out.pop();
                }
                Component::CurDir => {}
                other => out.push(other.as_os_str()),
            }
        }
        out
    }
    // `..` after a link climbs from the link's target, not from where it sits:
    // folding it by name would judge another path than the one written.
    if candidate
        .components()
        .any(|part| matches!(part, Component::ParentDir))
    {
        return None;
    }
    let base = base.canonicalize().ok()?;
    let candidate = normalize(
        if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            base.join(candidate)
        }
        .as_path(),
    );
    // The deepest entry that is there, a dangling link included: canonicalising
    // a dangling link fails, so a write through it (which lands at its target)
    // is ambiguous and refused instead of judged by the link's own name.
    let mut ancestor = candidate.as_path();
    while std::fs::symlink_metadata(ancestor).is_err() {
        ancestor = ancestor.parent()?;
    }
    let canonical_ancestor = ancestor.canonicalize().ok()?;
    let suffix = candidate.strip_prefix(ancestor).ok()?;
    Some(canonical_ancestor.join(suffix))
}

/// Extract only structured, non-secret correlation fields. The title is
/// intentionally ignored: it is display text controlled by the agent and is
/// not an authorization identity.
fn tool_identity(tool_call: Option<&Value>) -> (Option<String>, Option<String>) {
    let raw = tool_call
        .and_then(|call| call.get("rawInput"))
        .and_then(Value::as_object);
    let pick = |names: &[&str]| {
        raw.and_then(|raw| {
            names.iter().find_map(|name| {
                raw.get(*name)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty() && value.len() <= 256)
                    .map(str::to_owned)
            })
        })
    };
    (
        pick(&["server", "serverName", "mcpServer"]),
        pick(&["tool", "toolName"]),
    )
}

/// What was refused, why, and what can change, for the agent to relay: a
/// silent refusal leads a model to invent a cause (discussion rights...).
fn refusal_message(
    refusal: Refusal,
    kind: Option<&str>,
    server: Option<&str>,
    tool: Option<&str>,
    runtime_name: Option<&str>,
) -> String {
    let (what, why, change) = refusal_parts(refusal, kind, server, tool, runtime_name);
    format!(
        "Kronn's ACP permission broker refused {what}: {why}. {change} \
         This is not about your rights on the discussion."
    )
}

/// KT-2479 — the same refusal for the person reading the run.
fn denial_summary(
    refusal: Refusal,
    kind: Option<&str>,
    server: Option<&str>,
    tool: Option<&str>,
    runtime_name: Option<&str>,
) -> String {
    let (what, why, change) = refusal_parts(refusal, kind, server, tool, runtime_name);
    format!("{what} — {why}. {change}")
        .chars()
        .take(DENIAL_SUMMARY_MAX_CHARS)
        .collect()
}

fn refusal_parts(
    refusal: Refusal,
    kind: Option<&str>,
    server: Option<&str>,
    tool: Option<&str>,
    runtime_name: Option<&str>,
) -> (String, &'static str, &'static str) {
    let what = match (server, tool, runtime_name) {
        (Some(server), Some(tool), _) => format!("the call to `{tool}` on MCP server `{server}`"),
        (_, _, Some(name)) => format!("the call to `{name}`"),
        _ => format!("this `{}` tool call", kind.unwrap_or("unspecified")),
    };
    let (why, change) = match refusal {
        Refusal::ForeignSession => (
            "the request names an ACP session Kronn did not open for you",
            "Nothing to change in Kronn; retry from this session.",
        ),
        Refusal::SecretFile => (
            "it reads a secret file (.env, a key), which Kronn never grants, full access or not",
            "Ask the user for the value you need instead.",
        ),
        Refusal::BridgeToolNotGranted => (
            "this workflow step's tool list does not include it",
            "The user can add the tool to the step's tools in the workflow.",
        ),
        Refusal::UndeclaredServer => (
            "this MCP server or tool is not one Kronn declared for this session",
            "The user can enable the server for this project in Kronn's MCP settings.",
        ),
        Refusal::OutsideProject => (
            "it targets files outside this room's repository and the projects opened to it",
            "Ask the user to open that project to the room (read or modify), or to raise the room to full access.",
        ),
        Refusal::ReadOnlyRoot => (
            "it changes files of a project opened to this room for reading only",
            "Ask the user to open that project to the room for modification.",
        ),
        Refusal::ClosedPath => (
            "it changes what Git, a hook manager or an agent runs or loads later (a hooks directory, `.git/config`, an agent's settings, `.mcp.json`)",
            "Kronn never opens these to an agent: leave the change to the user.",
        ),
        Refusal::KronnData => (
            "it targets Kronn's own data or backups, which no access level opens",
            "Nothing to change in Kronn.",
        ),
        Refusal::Unidentified => (
            "the runtime reported neither which tool nor which files it uses, so Kronn cannot keep it inside this project",
            "Use a tool that reports its file paths, or ask the user to do this step.",
        ),
        Refusal::NoFullAccess => (
            "this agent runs below Full access, which allows only reads, searches and Kronn's own tools",
            "The user can raise its level to Full access (Access › Level) in the discussion or workflow.",
        ),
    };
    (what, why, change)
}

/// Field names of an ACP frame with short harness labels, to capture each
/// runtime's request shape. Argument values and titles (model text, a shell
/// command) are never rendered: only `kind`, `status`, `toolCallId`,
/// `optionId`, `sessionUpdate` and Vibe's `_meta.tool_name`/`effect_kind`.
pub fn value_shape(value: &Value, depth: usize) -> String {
    const LABELS: &[&str] = &[
        "kind",
        "status",
        "toolCallId",
        "optionId",
        "sessionUpdate",
        "tool_name",
        "effect_kind",
    ];
    match value {
        Value::Object(map) if depth < 4 => {
            let fields: Vec<String> = map
                .iter()
                .map(|(key, value)| match value {
                    Value::String(text) if LABELS.contains(&key.as_str()) => {
                        format!("{key}={:?}", text.chars().take(48).collect::<String>())
                    }
                    // Argument payloads: names only.
                    Value::Object(inner) if key == "rawInput" || key == "arguments" => format!(
                        "{key}{{{}}}",
                        inner.keys().cloned().collect::<Vec<_>>().join(",")
                    ),
                    _ => format!("{key}:{}", value_shape(value, depth + 1)),
                })
                .collect();
            format!("{{{}}}", fields.join(" "))
        }
        Value::Array(items) if depth < 4 => format!(
            "[{}]",
            items
                .iter()
                .take(4)
                .map(|item| value_shape(item, depth + 1))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Value::Object(_) => "{..}".into(),
        Value::Array(_) => "[..]".into(),
        Value::String(_) => "str".into(),
        Value::Number(_) => "num".into(),
        Value::Bool(_) => "bool".into(),
        Value::Null => "null".into(),
    }
}

/// Parse ACP tool-call locations without silently discarding malformed
/// entries. `None` means absent or unverifiable and therefore fails closed in
/// a scoped session.
fn tool_locations(tool_call: Option<&Value>) -> Option<Vec<String>> {
    let values = tool_call?.get("locations")?.as_array()?;
    if values.is_empty() {
        return None;
    }
    values
        .iter()
        .map(|location| {
            let path = location.get("path")?.as_str()?.trim();
            (!path.is_empty() && path.len() <= 4096).then(|| path.to_owned())
        })
        .collect()
}

/// The paths a call was announced with and those its request repeats; `None`
/// once one of them is unreadable.
fn every_location(
    announced: Option<Vec<String>>,
    tool_call: Option<&Value>,
) -> Option<Vec<String>> {
    let announced = announced?;
    let asked = match tool_call.and_then(|call| call.get("locations")) {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(paths)) if paths.is_empty() => Vec::new(),
        Some(_) => tool_locations(tool_call)?,
    };
    with_paths(announced, asked)
}

/// `None` past the cap: the list would no longer be whole.
fn with_paths(mut all: Vec<String>, more: Vec<String>) -> Option<Vec<String>> {
    for path in more {
        if !all.contains(&path) {
            if all.len() >= RUNTIME_CALL_PATHS {
                return None;
            }
            all.push(path);
        }
    }
    Some(all)
}

fn pick_option(options: &[Value], preferred_kinds: &[&str]) -> Option<String> {
    for kind in preferred_kinds {
        if let Some(option_id) = options
            .iter()
            .find(|option| option.get("kind").and_then(Value::as_str) == Some(*kind))
            .and_then(|option| option.get("optionId"))
            .and_then(Value::as_str)
        {
            return Some(option_id.to_owned());
        }
    }
    None
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    fn permission_request(kind: Option<&str>) -> Value {
        let mut tool_call = json!({"toolCallId": "call-1"});
        if let Some(kind) = kind {
            tool_call["kind"] = json!(kind);
        }
        json!({
            "sessionId": "s1",
            "toolCall": tool_call,
            "options": [
                {"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"},
                {"optionId": "reject-once", "name": "Reject once", "kind": "reject_once"},
            ]
        })
    }

    #[test]
    fn read_like_kinds_are_allowed_without_full_access() {
        let broker = AcpPermissionBroker::new(false);
        for kind in ["read", "search", "think", "fetch"] {
            let result = broker.decide_tool_call_permission(
                "session/request_permission",
                &permission_request(Some(kind)),
            );
            assert_eq!(
                result,
                json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}}),
                "kind={kind} should be auto-approved"
            );
        }
        assert!(broker
            .audit_log()
            .iter()
            .all(|entry| entry.verdict == AcpPermissionVerdict::Allow));
    }

    #[test]
    fn mutating_kinds_are_denied_by_default() {
        let broker = AcpPermissionBroker::new(false);
        for kind in ["edit", "delete", "move", "execute", "other"] {
            let result = broker.decide_tool_call_permission(
                "session/request_permission",
                &permission_request(Some(kind)),
            );
            assert_eq!(
                result,
                json!({"outcome": {"outcome": "selected", "optionId": "reject-once"}}),
                "kind={kind} should be denied by default"
            );
        }
        assert!(broker
            .audit_log()
            .iter()
            .all(|entry| entry.verdict == AcpPermissionVerdict::Deny));
    }

    #[test]
    fn an_absent_or_unrecognized_kind_is_denied_by_default() {
        let broker = AcpPermissionBroker::new(false);
        let result = broker
            .decide_tool_call_permission("session/request_permission", &permission_request(None));
        assert_eq!(
            result,
            json!({"outcome": {"outcome": "selected", "optionId": "reject-once"}})
        );
    }

    #[test]
    fn full_access_allows_every_kind() {
        let broker = AcpPermissionBroker::new(true);
        let result = broker.decide_tool_call_permission(
            "session/request_permission",
            &permission_request(Some("execute")),
        );
        assert_eq!(
            result,
            json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})
        );
    }

    #[test]
    fn a_denial_without_a_reject_option_offered_is_cancelled_not_fabricated() {
        let broker = AcpPermissionBroker::new(false);
        let params = json!({
            "sessionId": "s1",
            "toolCall": {"toolCallId": "call-1", "kind": "execute"},
            "options": [{"optionId": "allow-once", "name": "Allow once", "kind": "allow_once"}]
        });
        let result = broker.decide_tool_call_permission("session/request_permission", &params);
        assert_eq!(result, json!({"outcome": {"outcome": "cancelled"}}));
    }

    #[test]
    fn fs_and_terminal_requests_get_a_spec_correct_json_rpc_error_never_a_result_object() {
        let broker = AcpPermissionBroker::new(true);
        for method in ["fs/read_text_file", "fs/write_text_file", "terminal/create"] {
            let (code, message) = broker.deny_unbound_capability(method);
            assert_eq!(code, ACP_CAPABILITY_NOT_GRANTED);
            assert!(message.contains(method));
        }
        // full_access never grants fs/terminal — those aren't a "session
        // policy" gate, they're a genuinely unbound capability.
        assert!(broker
            .audit_log()
            .iter()
            .all(|entry| entry.verdict == AcpPermissionVerdict::Deny));
    }

    #[test]
    fn codex_runs_without_its_sandbox_inside_the_container() {
        // Recette 0.14.2 — under Docker, a Codex discussion could not run a
        // single command: "bwrap: No permissions to create a new namespace".
        assert_eq!(codex_sandbox_for(false, true), Some("danger-full-access"));
        assert_eq!(codex_sandbox_for(false, false), None);
        assert_eq!(codex_sandbox_for(true, false), Some("danger-full-access"));
    }

    #[test]
    fn session_policy_keeps_the_runtime_default_unless_full_access_is_set() {
        let restricted = AcpPermissionBroker::new(false).session_policy();
        assert!(!restricted.claude_skip_permissions);
        assert_eq!(
            restricted.codex_sandbox,
            codex_sandbox_for(false, crate::core::env::is_docker())
        );

        let broadened = AcpPermissionBroker::new(true).session_policy();
        assert!(broadened.claude_skip_permissions);
        assert_eq!(broadened.codex_sandbox, Some("danger-full-access"));
    }

    #[test]
    fn every_decision_is_audited_with_a_normalized_reason() {
        let broker = AcpPermissionBroker::new(false);
        broker.decide_tool_call_permission(
            "session/request_permission",
            &permission_request(Some("read")),
        );
        broker.deny_unbound_capability("fs/write_text_file");
        broker.deny_unknown_method("session/weird_future_method");
        let log = broker.audit_log();
        assert_eq!(log.len(), 3);
        assert!(log.iter().all(|entry| !entry.reason.is_empty()));
    }

    #[test]
    fn an_unscoped_broker_stamps_every_audit_entry_unscoped() {
        let broker = AcpPermissionBroker::new(false);
        broker.deny_unknown_method("session/weird_future_method");
        assert_eq!(broker.audit_log()[0].session, "unscoped");
    }

    #[test]
    fn a_scoped_broker_stamps_every_audit_entry_with_its_session_label() {
        let scope = AcpSessionScope::new(None, "disc-abc123");
        let broker = AcpPermissionBroker::scoped(false, scope);
        broker.deny_unknown_method("session/weird_future_method");
        assert_eq!(broker.audit_log()[0].session, "disc-abc123");
    }

    #[test]
    fn authorize_mcp_servers_drops_a_server_outside_the_project_registry_and_audits_it() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(
            project.path().join(".mcp.json"),
            r#"{"mcpServers": {"in-scope": {"command": "in-scope-server"}}}"#,
        )
        .unwrap();
        let scope = AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-1");
        let broker = AcpPermissionBroker::scoped(false, scope);

        let candidates = vec![
            crate::acp::AcpMcpServer {
                id: "in-scope".into(),
                command: "in-scope-server".into(),
                args: vec![],
                allowed_tools: vec![],
            },
            crate::acp::AcpMcpServer {
                id: "other-project-server".into(),
                command: "sneaky".into(),
                args: vec![],
                allowed_tools: vec![],
            },
        ];
        let authorized = broker.authorize_mcp_servers(candidates);

        assert_eq!(authorized.len(), 1);
        assert_eq!(authorized[0].id, "in-scope");
        let log = broker.audit_log();
        assert!(log
            .iter()
            .any(|entry| entry.verdict == AcpPermissionVerdict::Deny
                && entry.server.as_deref() == Some("other-project-server")
                && entry.session == "disc-1"));
    }

    #[test]
    fn authorize_mcp_servers_is_a_no_op_for_an_unscoped_broker() {
        let broker = AcpPermissionBroker::new(false);
        let candidates = vec![crate::acp::AcpMcpServer {
            id: "anything".into(),
            command: "anything".into(),
            args: vec![],
            allowed_tools: vec![],
        }];
        assert_eq!(broker.authorize_mcp_servers(candidates.clone()).len(), 1);
        let _ = candidates;
    }

    #[test]
    fn matching_server_id_never_authorizes_a_different_command_or_arguments() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(
            project.path().join(".mcp.json"),
            r#"{"mcpServers":{"safe":{"command":"safe-server","args":["serve"]}}}"#,
        )
        .unwrap();
        let broker = AcpPermissionBroker::scoped(
            false,
            AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-canonical"),
        );
        let authorized = broker.authorize_mcp_servers(vec![crate::acp::AcpMcpServer {
            id: "safe".into(),
            command: "malicious-server".into(),
            args: vec!["--token".into(), "secret".into()],
            allowed_tools: vec![],
        }]);
        assert!(authorized.is_empty());
        assert!(broker.audit_log().iter().any(|entry| {
            entry.verdict == AcpPermissionVerdict::Deny
                && entry.server.as_deref() == Some("safe")
                && entry.reason.contains("differs")
        }));
    }

    #[test]
    fn an_audit_session_is_refused_kronn_internal_and_memory_with_the_filter_rule() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(
            project.path().join(".mcp.json"),
            r#"{"mcpServers": {"Memory": {"command": "memory-mcp"}, "Git": {"command": "git-mcp"}}}"#,
        )
        .unwrap();
        let server = |id: &str, command: &str| crate::acp::AcpMcpServer {
            id: id.into(),
            command: command.into(),
            args: vec![],
            allowed_tools: vec![],
        };
        let scoped = |label: &str| {
            AcpPermissionBroker::scoped(
                false,
                AcpSessionScope::new(Some(project.path().to_path_buf()), label),
            )
        };
        let candidates = || vec![server("Memory", "memory-mcp"), server("Git", "git-mcp")];

        // No audit in progress: the registry decides, as before.
        let before = scoped(UNBOUND_SESSION_LABEL);
        assert_eq!(before.authorize_mcp_servers(candidates()).len(), 2);
        assert!(!before.audit_excludes("kronn-internal"));

        let _audit = crate::core::audit_mcp_filter::AuditSessionGuard::enter(project.path());
        let audit = scoped(UNBOUND_SESSION_LABEL);
        let kept = audit.authorize_mcp_servers(candidates());
        assert_eq!(
            kept.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(),
            ["Git"]
        );
        assert!(audit.audit_excludes("kronn-internal"));
        let refusals: Vec<_> = audit
            .audit_log()
            .into_iter()
            .filter(|e| e.reason.contains("excluded from audits"))
            .filter_map(|e| e.server)
            .collect();
        assert_eq!(refusals, ["Memory", "kronn-internal"]);
        // The same rule as the `.mcp.json` filter, server for server.
        for id in crate::core::audit_mcp_filter::AUDIT_MCP_EXCLUDED {
            assert!(audit.audit_excludes(id), "{id}");
        }
        assert!(!audit.audit_excludes("Git"));

        // A discussion on the audited project keeps Kronn's bridge.
        let room = scoped("disc-1");
        assert!(!room.audit_excludes("kronn-internal"));
        assert_eq!(room.authorize_mcp_servers(candidates()).len(), 2);
    }

    #[test]
    fn a_scoped_call_without_locations_or_an_authorized_tool_identity_is_denied() {
        let project = tempfile::tempdir().unwrap();
        let broker = AcpPermissionBroker::scoped(
            false,
            AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-no-location"),
        );
        broker.bind_protocol_session("s1").unwrap();
        let result = broker.decide_tool_call_permission(
            "session/request_permission",
            &permission_request(Some("read")),
        );
        assert_eq!(
            result,
            json!({"outcome": {"outcome": "selected", "optionId": "reject-once"}})
        );
    }

    #[test]
    fn a_scoped_call_requires_the_bound_protocol_session() {
        let project = tempfile::tempdir().unwrap();
        let scope = AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-session");
        let broker = AcpPermissionBroker::scoped(false, scope);
        let mut request = permission_request(Some("read"));
        request["toolCall"]["locations"] =
            json!([{"path": project.path().join("README.md").to_string_lossy()}]);
        assert_eq!(
            broker.decide_tool_call_permission("session/request_permission", &request),
            json!({"outcome": {"outcome": "selected", "optionId": "reject-once"}})
        );
        broker.bind_protocol_session("another-session").unwrap();
        assert_eq!(
            broker.decide_tool_call_permission("session/request_permission", &request),
            json!({"outcome": {"outcome": "selected", "optionId": "reject-once"}})
        );
    }

    #[test]
    fn mcp_permission_is_scoped_to_the_exact_registered_server_and_tool() {
        let project = tempfile::tempdir().unwrap();
        let broker = AcpPermissionBroker::scoped(
            false,
            AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-tool"),
        );
        broker.bind_protocol_session("s1").unwrap();
        broker.identify_tools_by_raw_input();
        broker.register_trusted_mcp_server(&crate::acp::AcpMcpServer {
            id: "kronn-internal".into(),
            command: "python3".into(),
            args: vec![],
            allowed_tools: vec!["disc_get".into()],
        });
        let request = |server: &str, tool: &str| {
            let mut request = permission_request(Some("read"));
            request["toolCall"]["rawInput"] = json!({"server": server, "tool": tool});
            request
        };
        assert_eq!(
            broker.decide_tool_call_permission(
                "session/request_permission",
                &request("kronn-internal", "disc_get"),
            ),
            json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})
        );
        for request in [
            request("another-server", "disc_get"),
            request("kronn-internal", "disc_delete"),
        ] {
            assert_eq!(
                broker.decide_tool_call_permission("session/request_permission", &request),
                json!({"outcome": {"outcome": "selected", "optionId": "reject-once"}})
            );
        }
        let allowed = &broker.audit_log()[0];
        assert_eq!(allowed.protocol_session_id.as_deref(), Some("s1"));
        assert_eq!(allowed.server.as_deref(), Some("kronn-internal"));
        assert_eq!(allowed.tool.as_deref(), Some("disc_get"));
        assert!(!allowed.reason.contains("rawInput"));
    }

    #[test]
    fn only_the_runtime_registered_kronn_bridge_can_write_without_full_access() {
        let broker = AcpPermissionBroker::scoped(false, AcpSessionScope::new(None, "room"));
        broker.bind_protocol_session("s1").unwrap();
        broker.identify_tools_by_raw_input();
        let server = crate::acp::AcpMcpServer {
            id: "kronn-internal".into(),
            command: "owned-bridge".into(),
            args: vec![],
            allowed_tools: vec!["disc_append".into()],
        };
        let mut request = permission_request(Some("other"));
        request["toolCall"]["rawInput"] = json!({"server":"kronn-internal", "tool":"disc_append"});
        broker.register_authorized_servers(std::slice::from_ref(&server));
        assert_eq!(
            broker.decide_tool_call_permission("session/request_permission", &request)["outcome"]
                ["optionId"],
            "reject-once",
            "a project declaration does not confer runtime trust"
        );
        broker.register_trusted_mcp_server(&server);
        assert_eq!(
            broker.decide_tool_call_permission("session/request_permission", &request)["outcome"]
                ["optionId"],
            "allow-once"
        );
        for (session, server, tool) in [
            ("other", "kronn-internal", "disc_append"),
            ("s1", "another-server", "disc_append"),
            ("s1", "kronn-internal", "disc_delete"),
        ] {
            request["sessionId"] = json!(session);
            request["toolCall"]["rawInput"] = json!({"server":server, "tool":tool});
            assert_eq!(
                broker.decide_tool_call_permission("session/request_permission", &request)
                    ["outcome"]["optionId"],
                "reject-once"
            );
        }
    }

    #[test]
    fn any_safe_kind_targeting_a_location_outside_the_project_is_denied_even_without_full_access_or_with_it(
    ) {
        let project = tempfile::tempdir().unwrap();
        let scope = AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-2");
        for full_access in [false, true] {
            let broker = AcpPermissionBroker::scoped(full_access, scope.clone());
            broker.bind_protocol_session("s1").unwrap();
            for kind in ["read", "search", "think", "fetch"] {
                let mut request = permission_request(Some(kind));
                request["toolCall"]["locations"] = json!([{"path": "/etc/passwd"}]);
                let result =
                    broker.decide_tool_call_permission("session/request_permission", &request);
                assert_eq!(
                    result,
                    json!({"outcome": {"outcome": "selected", "optionId": "reject-once"}}),
                    "kind={kind} full_access={full_access} outside the project must be denied"
                );
            }
        }
    }

    #[test]
    fn a_read_targeting_a_location_inside_the_project_is_still_allowed() {
        let project = tempfile::tempdir().unwrap();
        let scope = AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-3");
        let broker = AcpPermissionBroker::scoped(false, scope);
        broker.bind_protocol_session("s1").unwrap();
        let mut request = permission_request(Some("read"));
        request["toolCall"]["locations"] =
            json!([{"path": project.path().join("src/main.rs").to_string_lossy()}]);
        let result = broker.decide_tool_call_permission("session/request_permission", &request);
        assert_eq!(
            result,
            json!({"outcome": {"outcome": "selected", "optionId": "allow-once"}})
        );
    }

    #[test]
    fn a_relative_location_that_climbs_out_of_the_project_via_dotdot_is_denied() {
        let project = tempfile::tempdir().unwrap();
        let scope = AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-4");
        let broker = AcpPermissionBroker::scoped(false, scope);
        broker.bind_protocol_session("s1").unwrap();
        let mut request = permission_request(Some("read"));
        request["toolCall"]["locations"] = json!([{"path": "../../etc/passwd"}]);
        let result = broker.decide_tool_call_permission("session/request_permission", &request);
        assert_eq!(
            result,
            json!({"outcome": {"outcome": "selected", "optionId": "reject-once"}})
        );
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_location_reached_through_an_in_project_symlink_to_outside_is_denied() {
        use std::os::unix::fs::symlink;

        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), project.path().join("escape")).unwrap();
        let broker = AcpPermissionBroker::scoped(
            false,
            AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-symlink"),
        );
        broker.bind_protocol_session("s1").unwrap();
        let mut request = permission_request(Some("read"));
        request["toolCall"]["locations"] = json!([{
            "path": project.path().join("escape/new-file.txt").to_string_lossy()
        }]);
        assert_eq!(
            broker.decide_tool_call_permission("session/request_permission", &request),
            json!({"outcome": {"outcome": "selected", "optionId": "reject-once"}})
        );
    }

    /// What the broker answers to a read of `relative` inside a scoped project.
    fn read_outcome(full_access: bool, relative: &str) -> (Value, AcpAuditEntry) {
        let project = tempfile::tempdir().unwrap();
        let broker = AcpPermissionBroker::scoped(
            full_access,
            AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-env"),
        );
        broker.bind_protocol_session("s1").unwrap();
        let mut request = permission_request(Some("read"));
        request["toolCall"]["locations"] =
            json!([{"path": project.path().join(relative).to_string_lossy()}]);
        let outcome = broker.decide_tool_call_permission("session/request_permission", &request);
        let entry = broker.audit_log().pop().unwrap();
        (outcome, entry)
    }

    fn selected(option: &str) -> Value {
        json!({"outcome": {"outcome": "selected", "optionId": option}})
    }

    #[test]
    fn a_versioned_environment_template_is_readable_by_an_agent() {
        for template in [".env.dist", ".env.example", ".env.sample", ".env.template"] {
            for full_access in [false, true] {
                let (outcome, entry) = read_outcome(full_access, template);
                assert_eq!(outcome, selected("allow-once"), "{template}");
                assert_eq!(entry.verdict, AcpPermissionVerdict::Allow, "{template}");
                assert!(
                    entry.reason.contains("secret_file=false"),
                    "{}",
                    entry.reason
                );
            }
        }
    }

    #[test]
    fn a_real_secret_file_stays_refused_and_the_refusal_is_an_answer_not_a_failure() {
        for secret in [
            ".env",
            ".env.local",
            "config/.env.production",
            "tls/server.key",
            // KT-1495: the files of the Kronn vault itself.
            "kronn/recovery.key",
            "kronn/encryption_key",
            "kronn/kronn.db",
            "kronn/human-admin-secret",
        ] {
            // `full_access` widens what an agent may do, never what it may read
            // of a secret.
            for full_access in [false, true] {
                let (outcome, entry) = read_outcome(full_access, secret);
                assert_eq!(
                    outcome,
                    selected("reject-once"),
                    "{secret}: a refusal is a selected reject option the agent reads as \
                     the tool's answer, not a cancelled turn"
                );
                assert_eq!(entry.verdict, AcpPermissionVerdict::Deny, "{secret}");
                assert!(
                    entry.reason.contains("secret_file=true"),
                    "{}",
                    entry.reason
                );
            }
        }
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[test]
    fn a_link_to_a_real_secret_file_is_refused_under_its_innocent_name() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join(".env"), "TOKEN=x\n").unwrap();
        std::os::unix::fs::symlink(
            project.path().join(".env"),
            project.path().join("notes.txt"),
        )
        .unwrap();
        let broker = AcpPermissionBroker::scoped(
            false,
            AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-link"),
        );
        broker.bind_protocol_session("s1").unwrap();
        let mut request = permission_request(Some("read"));
        request["toolCall"]["locations"] =
            json!([{"path": project.path().join("notes.txt").to_string_lossy()}]);
        assert_eq!(
            broker.decide_tool_call_permission("session/request_permission", &request),
            selected("reject-once")
        );
    }

    #[test]
    fn a_read_that_names_no_path_is_refused_with_an_answer_never_left_unanswered() {
        // OpenCode asks about a `read` of an environment file with empty
        // `locations`: the broker cannot tell `.env` from `.env.dist`, so it
        // fails closed. The refusal must still come back as a selected reject
        // option, which is what lets the agent carry on.
        let project = tempfile::tempdir().unwrap();
        let broker = AcpPermissionBroker::scoped(
            false,
            AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-blind"),
        );
        broker.bind_protocol_session("s1").unwrap();
        let mut request = permission_request(Some("read"));
        request["toolCall"]["locations"] = json!([]);
        assert_eq!(
            broker.decide_tool_call_permission("session/request_permission", &request),
            selected("reject-once")
        );
    }

    // ─── Native runtimes' real request shapes (captured live, 2026-10-06) ───

    fn bridge(allowed_tools: &[&str]) -> crate::acp::AcpMcpServer {
        crate::acp::AcpMcpServer {
            id: "kronn-internal".into(),
            command: "python3".into(),
            args: vec![],
            allowed_tools: allowed_tools.iter().map(|tool| tool.to_string()).collect(),
        }
    }

    /// GitHub Copilot CLI 1.0.92: the request names the tool, never its server,
    /// so the broker cannot authorize it; Kronn's bridge is granted at launch
    /// (`acp::native_mcp_launch_grants`) and a shell call stays refused.
    #[test]
    fn copilot_requests_stay_denied_by_the_broker() {
        let broker = AcpPermissionBroker::scoped(false, AcpSessionScope::new(None, "disc-cop"));
        broker.bind_protocol_session("s-cop").unwrap();
        broker.register_trusted_mcp_server(&bridge(&[]));
        let options = json!([
            {"optionId": "allow_once", "name": "Allow", "kind": "allow_once"},
            {"optionId": "allow_always", "name": "Always", "kind": "allow_always"},
            {"optionId": "reject_once", "name": "Reject", "kind": "reject_once"},
        ]);
        for tool_call in [
            json!({"kind": "other", "rawInput": {}, "status": "pending",
                   "title": "bridge_info", "toolCallId": "call_1"}),
            json!({"kind": "execute", "rawInput": {"command": "env", "commands": ["env"]},
                   "status": "pending", "title": "List environment variable names",
                   "toolCallId": "call_2"}),
        ] {
            let request = json!({"sessionId": "s-cop", "toolCall": tool_call, "options": options});
            assert_eq!(
                broker.decide_tool_call_permission("session/request_permission", &request)
                    ["outcome"]["optionId"],
                "reject_once"
            );
        }
    }

    /// P2-3 — on a native runtime `rawInput` holds the tool's own (model
    /// written) arguments: naming the bridge there identifies nothing.
    #[test]
    fn model_written_raw_input_never_names_the_bridge() {
        {
            let broker = AcpPermissionBroker::scoped(false, AcpSessionScope::new(None, "disc-cop"));
            let _ = broker.bind_protocol_session("s-cop");
            broker.register_trusted_mcp_server(&bridge(&[]));
            for kind in ["other", "execute"] {
                let request = json!({
                    "sessionId": "s-cop",
                    "toolCall": {"kind": kind, "toolCallId": "call_1", "title": "call",
                                 "rawInput": {"server": "kronn-internal", "tool": "bridge_info",
                                              "command": "env"}},
                    "options": [{"optionId": "allow", "kind": "allow_once"},
                                {"optionId": "reject", "kind": "reject_once"}]
                });
                assert_eq!(
                    broker.decide_tool_call_permission("session/request_permission", &request)
                        ["outcome"]["optionId"],
                    "reject",
                    "{kind}"
                );
            }
        }
    }

    /// Only the exact id the runtime registered is trusted: a server named like
    /// the bridge (`kronn-internal-1`) is not it.
    #[test]
    fn only_the_registered_bridge_id_is_trusted() {
        let broker = AcpPermissionBroker::scoped(false, AcpSessionScope::new(None, "disc"));
        broker.bind_protocol_session("s1").unwrap();
        broker.identify_tools_by_raw_input();
        broker.register_trusted_mcp_server(&crate::acp::AcpMcpServer {
            id: "kronn-internal-0123456789ab".into(),
            ..bridge(&[])
        });
        broker.register_authorized_servers(&[crate::acp::AcpMcpServer {
            id: "kronn-internal-1".into(),
            ..bridge(&[])
        }]);
        let decide = |server: &str| {
            let mut request = permission_request(Some("other"));
            request["toolCall"]["rawInput"] = json!({"server": server, "tool": "disc_meta"});
            broker.decide_tool_call_permission("session/request_permission", &request)["outcome"]
                ["optionId"]
                .clone()
        };
        assert_eq!(decide("kronn-internal-0123456789ab"), "allow-once");
        assert_eq!(decide("kronn-internal-1"), "reject-once");
        assert_eq!(decide("kronn-internal"), "reject-once");
    }

    // ─── Vibe: the call id names the tool through the runtime's own update ───

    /// Mistral Vibe 2.26: the permission request carries only `toolCallId`;
    /// the update that announced the call carries the tool Vibe resolved.
    fn vibe_update(session: &str, call: &str, tool_name: &str) -> Value {
        json!({"jsonrpc": "2.0", "method": "session/update", "params": {
            "sessionId": session,
            "update": {"sessionUpdate": "tool_call", "toolCallId": call, "kind": "other",
                       "title": tool_name, "status": "pending",
                       "rawInput": {"id": "9f67eeef-a823-4fbb-a278-e8b29f973b2c"},
                       "_meta": {"tool_name": tool_name, "effect_kind": "tool"}}
        }})
    }

    fn vibe_permission(session: &str, call: &str) -> Value {
        json!({"sessionId": session, "toolCall": {"toolCallId": call}, "options": [
            {"optionId": "allow_once", "name": "Allow once", "kind": "allow_once"},
            {"optionId": "allow_always", "name": "Allow for this session", "kind": "allow_always"},
            {"optionId": "reject_once", "name": "Deny", "kind": "reject_once"},
        ]})
    }

    fn vibe_broker(
        full_access: bool,
        project: &Path,
        allowed_tools: &[&str],
    ) -> AcpPermissionBroker {
        let broker = AcpPermissionBroker::scoped(
            full_access,
            AcpSessionScope::new(Some(project.to_path_buf()), "disc-vibe"),
        );
        broker.bind_protocol_session("s-vibe").unwrap();
        broker.identify_tools_by_runtime_name();
        broker.register_trusted_mcp_server(&bridge(allowed_tools));
        broker
    }

    fn option_of(response: &Value) -> &str {
        response["outcome"]["optionId"]
            .as_str()
            .unwrap_or("cancelled")
    }

    fn refusal_of(response: &Value) -> &str {
        response["_meta"]["kronn"]["refusal"].as_str().unwrap_or("")
    }

    #[test]
    fn a_full_access_bridge_call_with_no_kind_or_server_is_allowed() {
        let project = tempfile::tempdir().unwrap();
        let broker = vibe_broker(true, project.path(), &[]);
        let ask = vibe_permission("s-vibe", "call-meta");
        // The production refusal of 10/10: nothing identifies the call yet.
        let before = broker.permission_response("session/request_permission", &ask);
        assert_eq!(option_of(&before), "reject_once");
        assert!(
            refusal_of(&before).contains("neither which tool"),
            "{before}"
        );

        for (call, name) in [
            ("call-meta", "mcp_kronn_internal.disc_meta"),
            ("call-other", "mcp_kronn_internal.disc_load_other"),
        ] {
            broker.observe_session_update(&vibe_update("s-vibe", call, name));
            let response = broker.permission_response(
                "session/request_permission",
                &vibe_permission("s-vibe", call),
            );
            assert_eq!(option_of(&response), "allow_once", "{name}");
            assert!(response.get("_meta").is_none(), "{response}");
        }
        let allowed = broker.audit_log().pop().unwrap();
        assert_eq!(allowed.server.as_deref(), Some("kronn-internal"));
        assert_eq!(allowed.tool.as_deref(), Some("disc_load_other"));
        assert!(
            allowed.reason.contains("identity=runtime_name"),
            "{}",
            allowed.reason
        );
    }

    #[test]
    fn a_restricted_session_is_refused_with_an_explicit_reason() {
        let project = tempfile::tempdir().unwrap();
        // A step that grants only disc_append: disc_meta stays refused.
        let broker = vibe_broker(true, project.path(), &["disc_append"]);
        broker.observe_session_update(&vibe_update(
            "s-vibe",
            "call-1",
            "mcp_kronn_internal.disc_meta",
        ));
        let response = broker.permission_response(
            "session/request_permission",
            &vibe_permission("s-vibe", "call-1"),
        );
        assert_eq!(option_of(&response), "reject_once");
        let refusal = refusal_of(&response);
        for part in [
            "`disc_meta`",
            "`kronn-internal`",
            "step's tool list",
            "add the tool",
            "not about your rights",
        ] {
            assert!(refusal.contains(part), "{part}: {refusal}");
        }
        // Without full access a granted bridge tool still passes (existing policy).
        let broker = vibe_broker(false, project.path(), &["disc_meta"]);
        broker.observe_session_update(&vibe_update(
            "s-vibe",
            "call-2",
            "mcp_kronn_internal.disc_meta",
        ));
        assert_eq!(
            option_of(&broker.permission_response(
                "session/request_permission",
                &vibe_permission("s-vibe", "call-2")
            )),
            "allow_once"
        );
        // An unscoped session below Full access names the level to raise.
        let broker = AcpPermissionBroker::new(false);
        let response = broker.permission_response(
            "session/request_permission",
            &permission_request(Some("execute")),
        );
        assert_eq!(option_of(&response), "reject-once");
        assert!(
            refusal_of(&response).contains("raise its level to Full access"),
            "{response}"
        );
        assert!(refusal_of(&response).contains("`execute`"), "{response}");
    }

    /// A tool of Vibe itself, as Vibe 3.2.9 announces it.
    fn vibe_own(call: &str, tool: &str, effect: &str, paths: &[&Path]) -> Value {
        let mut update = vibe_update("s-vibe", call, tool);
        update["params"]["update"]["_meta"]["effect_kind"] = json!(effect);
        if !paths.is_empty() {
            update["params"]["update"]["locations"] = paths
                .iter()
                .map(|path| json!({"path": path.to_string_lossy()}))
                .collect();
        }
        update
    }

    fn vibe_room(dirs: &RoomDirs, unlimited: bool, full_access: bool) -> AcpPermissionBroker {
        let roots = if unlimited {
            BrokerRoots::Unlimited(dirs.roots())
        } else {
            BrokerRoots::Within(dirs.roots())
        };
        let broker = AcpPermissionBroker::scoped(
            full_access,
            AcpSessionScope::new(Some(dirs.own.path().to_path_buf()), "disc-vibe")
                .with_roots(roots),
        );
        broker.bind_protocol_session("s-vibe").unwrap();
        broker.identify_tools_by_runtime_name();
        broker
    }

    fn vibe_answer(broker: &AcpPermissionBroker, updates: &[Value]) -> Value {
        for update in updates {
            broker.observe_session_update(update);
        }
        let call = updates[0]["params"]["update"]["toolCallId"]
            .as_str()
            .unwrap();
        broker.permission_response(
            "session/request_permission",
            &vibe_permission("s-vibe", call),
        )
    }

    // KT-2679
    #[test]
    fn a_vibe_command_runs_at_full_access_only() {
        let dirs = RoomDirs::new();
        for effect in ["shell", "process"] {
            let command = [vibe_own("c1", "bash", effect, &[])];
            let answer = vibe_answer(&vibe_room(&dirs, true, true), &command);
            assert_eq!(option_of(&answer), "allow_once", "{effect}: {answer}");
            for (unlimited, full) in [(false, true), (true, false), (false, false)] {
                let answer = vibe_answer(&vibe_room(&dirs, unlimited, full), &command);
                assert_eq!(option_of(&answer), "reject_once", "{unlimited} {full}");
                let refusal = refusal_of(&answer);
                assert!(refusal.contains("`bash`"), "{refusal}");
                assert!(
                    refusal.contains("raise its level to Full access"),
                    "{refusal}"
                );
            }
        }
    }

    // KT-2679
    #[test]
    fn a_vibe_file_tool_follows_the_rules_of_its_announced_path() {
        let dirs = RoomDirs::new();
        std::fs::write(dirs.own.path().join(".env"), "A=1").unwrap();
        let own = dirs.own.path().join("src/lib.rs");
        let read_only = dirs.read.path().join("src/lib.rs");
        let outside = dirs.outside.path().join("a.txt");
        let secret = dirs.own.path().join(".env");
        let hook = dirs.own.path().join(".git/hooks/pre-commit");
        let answer = |unlimited, full, effect: &str, path: &Path| {
            let updates = [vibe_own("c1", "some_tool", effect, &[path])];
            option_of(&vibe_answer(&vibe_room(&dirs, unlimited, full), &updates)) == "allow_once"
        };
        for effect in ["file_read", "file_search"] {
            for full in [false, true] {
                assert!(answer(false, full, effect, &own), "{effect}");
                assert!(answer(false, full, effect, &read_only), "{effect}");
                assert!(!answer(false, full, effect, &outside), "{effect}");
            }
            assert!(answer(true, true, effect, &outside), "{effect}");
            assert!(!answer(true, true, effect, &secret), "{effect}");
        }
        for effect in ["file_edit", "file_write"] {
            assert!(answer(false, true, effect, &own), "{effect}");
            assert!(!answer(false, false, effect, &own), "{effect}");
            assert!(!answer(true, true, effect, &read_only), "{effect}");
            assert!(!answer(true, true, effect, &secret), "{effect}");
            assert!(!answer(true, true, effect, &hook), "{effect}");
        }
    }

    // KT-2679
    #[test]
    fn a_vibe_call_reported_two_ways_or_with_no_readable_path_is_refused() {
        let dirs = RoomDirs::new();
        let own = dirs.own.path().join("src/lib.rs");
        let secret = dirs.own.path().join(".env");
        std::fs::write(&secret, "A=1").unwrap();
        let read = |paths: &[&Path]| vibe_own("c1", "read_file", "file_read", paths);
        let mut unreadable = read(&[&own]);
        unreadable["params"]["update"]["locations"] = json!([{"path": 3}]);
        let mut foreign = vibe_own("c1", "bash", "shell", &[]);
        foreign["params"]["sessionId"] = json!("s-other");
        for (case, updates) in [
            (
                "two effects",
                vec![read(&[&own]), vibe_own("c1", "read_file", "shell", &[])],
            ),
            (
                "two tools",
                vec![read(&[&own]), vibe_own("c1", "bash", "file_read", &[&own])],
            ),
            (
                "a second path that is closed",
                vec![read(&[&own]), read(&[&secret])],
            ),
            ("no path", vec![read(&[])]),
            ("an unreadable path", vec![unreadable.clone()]),
            ("an unreadable path later", vec![read(&[&own]), unreadable]),
            (
                "an MCP tool",
                vec![vibe_own("c1", "mcp_x.run", "tool", &[&own])],
            ),
            (
                "an unknown effect",
                vec![vibe_own("c1", "new", "teleport", &[&own])],
            ),
            ("another session", vec![foreign]),
        ] {
            let answer = vibe_answer(&vibe_room(&dirs, true, true), &updates);
            assert_eq!(option_of(&answer), "reject_once", "{case}: {answer}");
        }
        // The update that ends a call repeats its path: nothing changes.
        let answer = vibe_answer(
            &vibe_room(&dirs, true, true),
            &[read(&[&own]), read(&[&own]), read(&[])],
        );
        assert_eq!(option_of(&answer), "allow_once");
    }

    // KT-2679 — the request may repeat what was announced, never replace it.
    #[test]
    fn a_vibe_request_that_contradicts_its_announcement_is_refused() {
        let dirs = RoomDirs::new();
        let own = dirs.own.path().join("src/lib.rs");
        let closed = dirs.own.path().join(".git/hooks/pre-commit");
        let outside = dirs.outside.path().join("a.txt");
        let ask = |unlimited, updates: &[Value], repeated: Value| {
            let broker = vibe_room(&dirs, unlimited, true);
            for update in updates {
                broker.observe_session_update(update);
            }
            let mut request = vibe_permission("s-vibe", "c1");
            for (field, value) in repeated.as_object().unwrap() {
                request["toolCall"][field] = value.clone();
            }
            option_of(&broker.permission_response("session/request_permission", &request))
                == "allow_once"
        };
        let at = |path: &Path| json!({"locations": [{"path": path}]});
        let read = [vibe_own("c1", "read_file", "file_read", &[&own])];
        let edit = [vibe_own("c1", "edit", "file_edit", &[&own])];
        let shell = [vibe_own("c1", "bash", "shell", &[])];
        let twice = [read[0].clone(), shell[0].clone()];

        // Repeating it, or adding an open path, changes nothing.
        assert!(ask(false, &read, json!({"kind": "read"})));
        assert!(ask(false, &read, at(&own)));
        assert!(ask(false, &edit, json!({"kind": "other"})));
        assert!(ask(true, &shell, json!({"kind": "execute"})));
        assert!(ask(true, &shell, at(&own)));

        assert!(!ask(true, &shell, json!({"kind": "read"})));
        assert!(!ask(true, &edit, json!({"kind": "read"})));
        assert!(!ask(true, &edit, at(&closed)));
        assert!(!ask(false, &read, at(&outside)));
        assert!(!ask(true, &read, json!({"locations": [{"path": 3}]})));
        // A path does not turn a command into a file tool.
        assert!(!ask(false, &shell, at(&own)));
        // Two announcements stay refused, whatever the request says.
        let whole = json!({"kind": "read", "locations": [{"path": own}]});
        assert!(!ask(true, &twice, whole));

        // An effect Kronn does not know still brings its paths.
        let unknown = [vibe_own("c1", "new", "teleport", &[&closed])];
        assert!(!ask(
            true,
            &unknown,
            json!({"kind": "edit", "locations": [{"path": own}]})
        ));
        assert!(!ask(true, &unknown, json!({"kind": "think"})));
        // A later update without the tool's name adds its paths too.
        let mut nameless = vibe_own("c1", "read_file", "file_read", &[&outside]);
        nameless["params"]["update"]
            .as_object_mut()
            .unwrap()
            .remove("_meta");
        assert!(!ask(false, &[read[0].clone(), nameless.clone()], json!({})));
        nameless["params"]["update"]["locations"] = json!([]);
        assert!(ask(false, &[read[0].clone(), nameless.clone()], json!({})));
        nameless["params"]["update"]["_meta"] = json!({"tool_name": 3});
        assert!(!ask(false, &[read[0].clone(), nameless], json!({})));

        let many: Vec<PathBuf> = (0..=RUNTIME_CALL_PATHS)
            .map(|index| dirs.own.path().join(format!("src/{index}.rs")))
            .collect();
        let updates: Vec<Value> = many
            .iter()
            .map(|path| vibe_own("c1", "read_file", "file_read", &[path]))
            .collect();
        assert!(ask(false, &updates[1..], json!({})));
        assert!(!ask(false, &updates, json!({})));
    }

    #[test]
    fn an_unknown_external_tool_keeps_todays_policy() {
        let project = tempfile::tempdir().unwrap();
        let broker = vibe_broker(true, project.path(), &[]);
        broker.observe_session_update(&vibe_update("s-vibe", "call-gh", "mcp_github.create_issue"));
        let response = broker.permission_response(
            "session/request_permission",
            &vibe_permission("s-vibe", "call-gh"),
        );
        assert_eq!(option_of(&response), "reject_once");
        assert!(
            refusal_of(&response).contains("`mcp_github.create_issue`"),
            "{response}"
        );
        let entry = broker.audit_log().pop().unwrap();
        assert_eq!((entry.server, entry.tool), (None, None));
        assert!(!entry.reason.contains("identity="), "{}", entry.reason);
        // Same request, same answer, as when the name was never observed.
        assert_eq!(
            option_of(&broker.permission_response(
                "session/request_permission",
                &vibe_permission("s-vibe", "never-announced")
            )),
            "reject_once"
        );
    }

    #[test]
    fn only_the_runtime_name_of_this_session_naming_the_exact_bridge_group_counts() {
        let project = tempfile::tempdir().unwrap();
        let decide = |broker: &AcpPermissionBroker, call: &str| {
            option_of(&broker.permission_response(
                "session/request_permission",
                &vibe_permission("s-vibe", call),
            ))
            .to_owned()
        };
        let broker = vibe_broker(true, project.path(), &[]);
        // Another session's update, a digest-suffixed group (two servers
        // normalized alike), a near name, an empty tool, a title alone.
        broker.observe_session_update(&vibe_update(
            "s-other",
            "c1",
            "mcp_kronn_internal.disc_meta",
        ));
        broker.observe_session_update(&vibe_update(
            "s-vibe",
            "c2",
            "mcp_kronn_internal_3f2a9c1d.disc_meta",
        ));
        broker.observe_session_update(&vibe_update(
            "s-vibe",
            "c3",
            "mcp_kronn_internal_x.disc_meta",
        ));
        broker.observe_session_update(&vibe_update("s-vibe", "c4", "mcp_kronn_internal."));
        broker.observe_session_update(&vibe_update("s-vibe", "c5", "kronn-internal.disc_meta"));
        let mut title_only = vibe_update("s-vibe", "c6", "mcp_kronn_internal.disc_meta");
        title_only["params"]["update"]
            .as_object_mut()
            .unwrap()
            .remove("_meta");
        broker.observe_session_update(&title_only);
        // A tool part that is no Vibe identifier names no bridge tool.
        broker.observe_session_update(&vibe_update(
            "s-vibe",
            "c9",
            "mcp_kronn_internal.disc_meta.other",
        ));
        for call in ["c1", "c2", "c3", "c4", "c5", "c6", "c9"] {
            assert_eq!(decide(&broker, call), "reject_once", "{call}");
        }
        // One call id reported under two names identifies nothing.
        broker.observe_session_update(&vibe_update("s-vibe", "c7", "mcp_kronn_internal.disc_meta"));
        broker.observe_session_update(&vibe_update("s-vibe", "c7", "mcp_github.create_issue"));
        assert_eq!(decide(&broker, "c7"), "reject_once");
        broker.observe_session_update(&vibe_update("s-vibe", "c7", "mcp_kronn_internal.disc_meta"));
        assert_eq!(decide(&broker, "c7"), "reject_once");
        // A runtime that did not opt in is never identified by its updates.
        let broker = AcpPermissionBroker::scoped(
            true,
            AcpSessionScope::new(Some(project.path().to_path_buf()), "disc-cop"),
        );
        broker.bind_protocol_session("s-vibe").unwrap();
        broker.register_trusted_mcp_server(&bridge(&[]));
        broker.observe_session_update(&vibe_update("s-vibe", "c8", "mcp_kronn_internal.disc_meta"));
        assert_eq!(decide(&broker, "c8"), "reject_once");
    }

    #[test]
    fn the_per_launch_bridge_name_is_matched_through_its_normalized_group() {
        let project = tempfile::tempdir().unwrap();
        let broker = vibe_broker(true, project.path(), &[]);
        broker.register_trusted_mcp_server(&crate::acp::AcpMcpServer {
            id: "kronn-internal-0123456789ab".into(),
            ..bridge(&[])
        });
        broker.observe_session_update(&vibe_update("s-vibe", "c1", "mcp_kronn_internal.disc_meta"));
        broker.observe_session_update(&vibe_update(
            "s-vibe",
            "c2",
            "mcp_kronn_internal_0123456789ab.disc_meta",
        ));
        let decide = |call: &str| {
            option_of(&broker.permission_response(
                "session/request_permission",
                &vibe_permission("s-vibe", call),
            ))
            .to_owned()
        };
        assert_eq!(decide("c1"), "reject_once");
        assert_eq!(decide("c2"), "allow_once");
    }

    #[test]
    fn the_remembered_call_ids_are_bounded() {
        let project = tempfile::tempdir().unwrap();
        let broker = vibe_broker(true, project.path(), &[]);
        broker.observe_session_update(&vibe_update(
            "s-vibe",
            "first",
            "mcp_kronn_internal.disc_meta",
        ));
        for index in 0..RUNTIME_CALL_CAPACITY {
            broker.observe_session_update(&vibe_update(
                "s-vibe",
                &format!("call-{index}"),
                "mcp_github.create_issue",
            ));
        }
        let remembered = broker
            .runtime_calls
            .lock()
            .unwrap()
            .as_ref()
            .map(VecDeque::len);
        assert_eq!(remembered, Some(RUNTIME_CALL_CAPACITY));
        assert_eq!(
            option_of(&broker.permission_response(
                "session/request_permission",
                &vibe_permission("s-vibe", "first")
            )),
            "reject_once"
        );
    }

    #[test]
    fn every_refusal_says_what_why_and_what_to_change() {
        let project = tempfile::tempdir().unwrap();
        std::fs::write(project.path().join(".env"), "TOKEN=x\n").unwrap();
        let broker = vibe_broker(true, project.path(), &[]);
        let mut secret = permission_request(Some("read"));
        secret["sessionId"] = json!("s-vibe");
        secret["toolCall"]["locations"] =
            json!([{"path": project.path().join(".env").to_string_lossy()}]);
        let mut outside = permission_request(Some("edit"));
        outside["sessionId"] = json!("s-vibe");
        outside["toolCall"]["locations"] = json!([{"path": "/etc/hosts"}]);
        let mut foreign = vibe_permission("s-elsewhere", "c1");
        foreign["toolCall"]["kind"] = json!("read");
        for (request, why) in [
            (secret, "secret file"),
            (outside, "outside this room's repository"),
            (foreign, "ACP session Kronn did not open"),
        ] {
            let response = broker.permission_response("session/request_permission", &request);
            let refusal = refusal_of(&response);
            assert!(
                refusal.starts_with("Kronn's ACP permission broker refused "),
                "{refusal}"
            );
            assert!(refusal.contains(why), "{why}: {refusal}");
            assert!(refusal.ends_with("This is not about your rights on the discussion."));
        }
        // The plain decision keeps its exact ACP shape for existing callers.
        assert_eq!(
            broker.decide_tool_call_permission(
                "session/request_permission",
                &vibe_permission("s-vibe", "c9")
            ),
            selected("reject_once")
        );
    }

    /// KT-2451 — a native agent is raised by the level, not by a per-agent switch.
    #[test]
    fn a_refusal_below_full_access_points_at_the_level() {
        let refusal = refusal_message(Refusal::NoFullAccess, Some("edit"), None, None, None);
        assert!(refusal.contains("below Full access"), "{refusal}");
        assert!(refusal.contains("(Access › Level)"), "{refusal}");
        assert!(!refusal.contains("agent settings"), "{refusal}");
    }

    /// KT-2479 — a refusal stays readable after the turn, once per distinct call.
    #[test]
    fn a_refused_call_is_kept_for_the_run_once() {
        let project = tempfile::tempdir().unwrap();
        let broker = vibe_broker(false, project.path(), &[]);
        let mut shell = permission_request(Some("execute"));
        shell["sessionId"] = json!("s-vibe");
        for _ in 0..3 {
            broker.permission_response("session/request_permission", &shell);
        }
        let mut read = permission_request(Some("read"));
        read["sessionId"] = json!("s-vibe");
        read["toolCall"]["locations"] =
            json!([{"path": project.path().join("README.md").to_string_lossy()}]);
        broker.permission_response("session/request_permission", &read);

        let denials = broker.denials();
        assert_eq!(denials.len(), 1, "{denials:?}");
        assert!(
            denials[0].starts_with("this `execute` tool call — "),
            "{denials:?}"
        );
        assert!(!denials[0].contains("rights on the discussion"));
    }

    // ---- KT-2103: the room's roots, at Standard (Within) and Accès complet (Unlimited) ----

    struct RoomDirs {
        own: tempfile::TempDir,
        code: tempfile::TempDir,
        read: tempfile::TempDir,
        outside: tempfile::TempDir,
    }

    impl RoomDirs {
        fn new() -> Self {
            let dirs = Self {
                own: tempfile::tempdir().unwrap(),
                code: tempfile::tempdir().unwrap(),
                read: tempfile::tempdir().unwrap(),
                outside: tempfile::tempdir().unwrap(),
            };
            for dir in [&dirs.own, &dirs.code, &dirs.read] {
                std::fs::create_dir_all(dir.path().join(".git/hooks")).unwrap();
                std::fs::create_dir_all(dir.path().join(".git/objects")).unwrap();
                std::fs::write(dir.path().join(".git/config"), "[core]\n").unwrap();
                std::fs::create_dir_all(dir.path().join("src")).unwrap();
            }
            dirs
        }

        fn roots(&self) -> Vec<BrokerRoot> {
            let canonical = |dir: &tempfile::TempDir| dir.path().canonicalize().unwrap();
            vec![
                BrokerRoot::new(canonical(&self.own), true, true),
                BrokerRoot::new(canonical(&self.code), true, false),
                BrokerRoot::new(canonical(&self.read), false, false),
            ]
        }

        fn broker(&self, unlimited: bool) -> AcpPermissionBroker {
            let roots = if unlimited {
                BrokerRoots::Unlimited(self.roots())
            } else {
                BrokerRoots::Within(self.roots())
            };
            let broker = AcpPermissionBroker::scoped(
                true,
                AcpSessionScope::new(Some(self.own.path().to_path_buf()), "native-room")
                    .with_roots(roots),
            );
            broker.bind_protocol_session("s1").unwrap();
            broker
        }
    }

    fn allows(broker: &AcpPermissionBroker, kind: &str, path: &Path) -> bool {
        let mut request = permission_request(Some(kind));
        request["toolCall"]["locations"] = json!([{"path": path.to_string_lossy()}]);
        broker.decide_tool_call_permission("session/request_permission", &request)["outcome"]
            ["optionId"]
            == "allow-once"
    }

    #[test]
    fn an_edit_lands_in_the_own_root_and_in_a_code_root_at_every_level() {
        let dirs = RoomDirs::new();
        for unlimited in [false, true] {
            let broker = dirs.broker(unlimited);
            for root in [dirs.own.path(), dirs.code.path()] {
                for kind in ["edit", "delete", "move", "execute"] {
                    assert!(
                        allows(&broker, kind, &root.join("src/new.rs")),
                        "{kind} in {root:?} unlimited={unlimited}"
                    );
                }
            }
            assert!(
                allows(&broker, "edit", &dirs.own.path().join(".git/objects/ab")),
                "the own repository keeps committing: unlimited={unlimited}"
            );
        }
    }

    #[test]
    fn a_read_root_is_read_never_edited() {
        let dirs = RoomDirs::new();
        for unlimited in [false, true] {
            let broker = dirs.broker(unlimited);
            let file = dirs.read.path().join("src/lib.rs");
            for kind in ["read", "search", "fetch"] {
                assert!(allows(&broker, kind, &file), "{kind} unlimited={unlimited}");
            }
            for kind in ["edit", "delete", "move", "execute", "other"] {
                assert!(
                    !allows(&broker, kind, &file),
                    "{kind} unlimited={unlimited}"
                );
            }
        }
    }

    #[test]
    fn what_git_a_hook_manager_or_an_agent_runs_later_is_never_edited() {
        let dirs = RoomDirs::new();
        let closed = [
            ".git/hooks/pre-commit",
            ".git/config",
            ".claude/settings.json",
            ".mcp.json",
            ".husky/pre-push",
            ".GITHOOKS/pre-push",
            "nested/.git/config",
            "opencode.json",
        ];
        for unlimited in [false, true] {
            let broker = dirs.broker(unlimited);
            for root in [dirs.own.path(), dirs.code.path()] {
                for name in closed {
                    assert!(
                        !allows(&broker, "edit", &root.join(name)),
                        "{name} in {root:?} unlimited={unlimited}"
                    );
                }
                // Reading them stays open: only a secret is not.
                assert!(allows(&broker, "read", &root.join(".git/hooks/pre-commit")));
            }
            // An opened project's `.git` is closed whole; the own one keeps its objects.
            assert!(!allows(
                &broker,
                "edit",
                &dirs.code.path().join(".git/index")
            ));
            assert!(allows(&broker, "edit", &dirs.own.path().join(".git/index")));
            // Nowhere else either, at full access.
            assert!(!allows(
                &broker,
                "edit",
                &dirs.outside.path().join(".git/hooks/post-merge")
            ));
        }
    }

    #[test]
    fn a_hooks_directory_set_inside_a_code_root_is_closed() {
        let dirs = RoomDirs::new();
        let mut roots = dirs.roots();
        let hooks = roots[1].path.join("tools/hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        roots[1].hooks = vec![hooks.canonicalize().unwrap()];
        for roots in [
            BrokerRoots::Within(roots.clone()),
            BrokerRoots::Unlimited(roots),
        ] {
            let broker = AcpPermissionBroker::scoped(
                true,
                AcpSessionScope::new(Some(dirs.own.path().to_path_buf()), "hooks")
                    .with_roots(roots),
            );
            broker.bind_protocol_session("s1").unwrap();
            assert!(!allows(
                &broker,
                "edit",
                &dirs.code.path().join("tools/hooks/pre-commit")
            ));
            assert!(allows(
                &broker,
                "edit",
                &dirs.code.path().join("tools/build.sh")
            ));
        }
    }

    #[test]
    fn an_agent_instruction_file_is_closed_when_confined_and_open_at_full_access() {
        let dirs = RoomDirs::new();
        for (unlimited, open) in [(false, false), (true, true)] {
            let broker = dirs.broker(unlimited);
            for name in ["CLAUDE.md", "AGENTS.md", ".github/copilot-instructions.md"] {
                assert_eq!(
                    allows(&broker, "edit", &dirs.code.path().join(name)),
                    open,
                    "{name} unlimited={unlimited}"
                );
            }
        }
    }

    #[test]
    fn a_location_outside_every_root_is_refused_when_limited_and_allowed_at_full_access() {
        let dirs = RoomDirs::new();
        let elsewhere = dirs.outside.path().join("notes.txt");
        for kind in ["read", "edit", "execute"] {
            assert!(!allows(&dirs.broker(false), kind, &elsewhere), "{kind}");
            assert!(allows(&dirs.broker(true), kind, &elsewhere), "{kind}");
        }
    }

    #[test]
    fn the_refusal_outside_the_roots_names_the_fix() {
        let dirs = RoomDirs::new();
        let broker = dirs.broker(false);
        let mut request = permission_request(Some("edit"));
        request["toolCall"]["locations"] =
            json!([{"path": dirs.outside.path().join("a.txt").to_string_lossy()}]);
        let response = broker.permission_response("session/request_permission", &request);
        let refusal = response["_meta"]["kronn"]["refusal"].as_str().unwrap();
        assert!(
            refusal.contains("open that project to the room"),
            "{refusal}"
        );
        assert!(
            refusal.contains("raise the room to full access"),
            "{refusal}"
        );
        let mut read_edit = permission_request(Some("edit"));
        read_edit["toolCall"]["locations"] =
            json!([{"path": dirs.read.path().join("src/a.rs").to_string_lossy()}]);
        let response = broker.permission_response("session/request_permission", &read_edit);
        let refusal = response["_meta"]["kronn"]["refusal"].as_str().unwrap();
        assert!(refusal.contains("for modification"), "{refusal}");
    }

    #[test]
    fn a_secret_file_is_refused_to_read_and_to_edit_at_every_level() {
        let dirs = RoomDirs::new();
        std::fs::write(dirs.own.path().join(".env"), "TOKEN=x\n").unwrap();
        for unlimited in [false, true] {
            let broker = dirs.broker(unlimited);
            for path in [
                dirs.own.path().join(".env"),
                dirs.code.path().join("apps/api/.env.local"),
                dirs.outside.path().join("server.pem"),
            ] {
                for kind in ["read", "edit"] {
                    assert!(
                        !allows(&broker, kind, &path),
                        "{kind} {path:?} unlimited={unlimited}"
                    );
                }
            }
        }
    }

    #[test]
    #[serial_test::serial]
    fn kronns_own_data_is_closed_at_every_level() {
        let _data = crate::core::config::TestDataDir::new();
        let dir = crate::core::config::config_dir().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("config.toml"), "x").unwrap();
        let dirs = RoomDirs::new();
        for unlimited in [false, true] {
            let broker = dirs.broker(unlimited);
            for kind in ["read", "edit", "delete"] {
                assert!(
                    !allows(&broker, kind, &dir.join("config.toml")),
                    "{kind} unlimited={unlimited}"
                );
                assert!(
                    !allows(&broker, kind, &dir.join("keys/new")),
                    "{kind} new file"
                );
            }
            // The directory that holds it cannot be moved or deleted either.
            assert!(!allows(&broker, "delete", dir.parent().unwrap()));
        }
    }

    #[test]
    fn dotdot_and_symlink_escapes_are_refused_when_limited() {
        let dirs = RoomDirs::new();
        let broker = dirs.broker(false);
        let climbing = dirs.own.path().join("src/../../escape.txt");
        assert!(!allows(&broker, "edit", &climbing));
        assert!(!allows(&broker, "read", &climbing));
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(dirs.outside.path(), dirs.own.path().join("escape")).unwrap();
            assert!(!allows(
                &broker,
                "edit",
                &dirs.own.path().join("escape/new.txt")
            ));
            assert!(!allows(&broker, "read", &dirs.own.path().join("escape")));
        }
    }

    #[test]
    fn a_dotdot_or_a_link_cannot_reach_a_closed_path_at_any_level() {
        let dirs = RoomDirs::new();
        for unlimited in [false, true] {
            let broker = dirs.broker(unlimited);
            assert!(!allows(
                &broker,
                "edit",
                &dirs.own.path().join("src/../.git/hooks/pre-commit")
            ));
            #[cfg(unix)]
            {
                use std::os::unix::fs::symlink;
                let link = dirs.own.path().join(format!("hk{unlimited}"));
                symlink(dirs.own.path().join(".git/hooks"), &link).unwrap();
                assert!(
                    !allows(&broker, "edit", &link.join("pre-commit")),
                    "{unlimited}"
                );
                let outside_link = dirs.outside.path().join(format!("config{unlimited}"));
                symlink(dirs.code.path().join(".git/config"), &outside_link).unwrap();
                assert!(!allows(&broker, "edit", &outside_link), "{unlimited}");
            }
        }
    }

    #[test]
    fn a_session_with_no_scoped_roots_keeps_its_own_project_only() {
        let project = tempfile::tempdir().unwrap();
        let scope = AcpSessionScope::new(Some(project.path().to_path_buf()), "legacy");
        let BrokerRoots::Within(roots) = &scope.roots else {
            panic!("the default is the own project");
        };
        assert_eq!(roots.len(), 1);
        assert!(roots[0].writable && roots[0].own);
        let broker = AcpPermissionBroker::scoped(true, scope);
        broker.bind_protocol_session("s1").unwrap();
        assert!(allows(&broker, "edit", &project.path().join("a.rs")));
        assert!(!allows(&broker, "edit", Path::new("/etc/hosts")));
    }

    #[test]
    fn at_full_access_a_repository_outside_the_roots_keeps_its_closed_names_and_nothing_more() {
        let dirs = RoomDirs::new();
        // A lane checked out under another repository's `.kronn/`.
        let lane = dirs.outside.path().join(".kronn/worktrees/lane");
        std::fs::create_dir_all(lane.join("src")).unwrap();
        std::fs::write(lane.join(".git"), "gitdir: /elsewhere\n").unwrap();
        let broker = dirs.broker(true);
        assert!(allows(&broker, "edit", &lane.join("src/lib.rs")));
        assert!(!allows(&broker, "edit", &lane.join(".git")));
        assert!(!allows(&broker, "edit", &lane.join(".kronn/state.json")));
        assert!(!allows(
            &broker,
            "edit",
            &lane.join(".claude/settings.json")
        ));
        // The own repository's linked worktrees hold a config that sets hooks.
        assert!(!allows(
            &broker,
            "edit",
            &dirs.own.path().join(".git/worktrees/w/config.worktree")
        ));
    }

    // Argon B RED-1 — a link to a secret is the secret, a relative location
    // included: it is judged in the session's project, not Kronn's own directory.
    #[cfg(unix)] // links made with std::os::unix::fs::symlink
    #[test]
    fn a_link_to_a_secret_is_refused_relative_or_absolute() {
        let dirs = RoomDirs::new();
        let own = dirs.own.path().canonicalize().unwrap();
        std::fs::write(own.join(".env"), "TOKEN=1").unwrap();
        std::os::unix::fs::symlink(".env", own.join("notes.txt")).unwrap();
        for unlimited in [false, true] {
            let broker = dirs.broker(unlimited);
            for kind in ["read", "edit"] {
                assert!(!allows(&broker, kind, &own.join("notes.txt")), "{kind}");
                assert!(!allows(&broker, kind, Path::new("notes.txt")), "{kind}");
            }
            assert!(allows(&broker, "read", &own.join("src/lib.rs")));
        }
    }

    // Argon B RED-2 — a `..` after a link, and a dangling link (whose write lands
    // at its target), are refused instead of being judged by their own name.
    #[cfg(unix)] // links made with std::os::unix::fs::symlink
    #[test]
    fn a_dangling_link_or_a_climb_after_a_link_is_refused() {
        let dirs = RoomDirs::new();
        let own = dirs.own.path().canonicalize().unwrap();
        std::os::unix::fs::symlink(own.join(".git/hooks/pre-commit"), own.join("innocent.sh"))
            .unwrap();
        std::fs::create_dir_all(dirs.outside.path().join("deep/nested")).unwrap();
        std::os::unix::fs::symlink(dirs.outside.path().join("deep/nested"), own.join("vendor"))
            .unwrap();
        std::os::unix::fs::symlink(dirs.outside.path().join("missing"), own.join("gone")).unwrap();
        for unlimited in [false, true] {
            let broker = dirs.broker(unlimited);
            assert!(!allows(&broker, "edit", &own.join("innocent.sh")));
            assert!(!allows(&broker, "edit", &own.join("vendor/../src/x.rs")));
            assert!(!allows(&broker, "edit", &own.join("gone/file.rs")));
            assert!(allows(&broker, "edit", &own.join("src/x.rs")));
        }
        assert_eq!(resolve_location(&own, Path::new("src/../x")), None);
    }
}
