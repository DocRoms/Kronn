//! The environment of every process Kronn starts on a caller's behalf: agent
//! CLIs (direct, adapters, native ACP), the project exec route, workflow Exec
//! steps, Quick Exec and the API-call credential CLIs (KT-1006, KT-1013).
//!
//! A child never inherits the backend's environment wholesale. It starts empty
//! (`env_clear`), receives the reviewed allow-list below from the backend's
//! environment, then the values its launch needs. [`seal`] runs last and drops
//! what no child may hold whatever added it: Kronn's admin token, the raw key,
//! another provider's key, and any secret-looking name nobody granted.

use std::ffi::{OsStr, OsString};
use std::path::Path;

/// Server-derived identity for one CLI-backed discussion agent executing a
/// durable task. The child process forwards this opaque context through the
/// Kronn MCP bridge; the backend still revalidates every field against the
/// execution and dispatch rows before accepting a delivery.
/// Identity of a room's own native agent for the current turn, derived by the
/// dispatcher from the running dispatch job. Like the worker context it only
/// travels in the process environment, never in the prompt or tool arguments.
#[derive(Debug, Clone, serde::Serialize)]
pub struct RoomAgentBridgeContext {
    pub discussion_id: String,
    pub agent_type: String,
    pub dispatch_job_id: String,
    pub source_message_id: String,
}

/// Capability of a workflow Agent step whose `room_id` names a room (KT-793).
/// Like the room agent's identity it only travels in the process environment;
/// the backend accepts it while that very step runs, and only for that room.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct WorkflowStepBridgeContext {
    pub discussion_id: String,
    pub run_id: String,
    pub step_key: String,
    pub capability: String,
}

impl std::fmt::Debug for WorkflowStepBridgeContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkflowStepBridgeContext")
            .field("discussion_id", &self.discussion_id)
            .field("run_id", &self.run_id)
            .field("step_key", &self.step_key)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct TaskWorkerBridgeContext {
    pub execution_id: String,
    pub discussion_id: String,
    pub agent_type: String,
    pub dispatch_job_id: String,
    pub source_message_id: String,
}

/// Variable the bridge reads its per-launch token from (layer B).
pub const BRIDGE_TOKEN_ENV: &str = "KRONN_BRIDGE_TOKEN";

/// Names no child process may receive, from any source.
pub const FORBIDDEN: &[&str] = &[
    // Kronn's admin bearer: an agent holding it is the operator.
    "KRONN_AUTH_TOKEN",
    // The raw encryption key (tier 1 of the key vault) and its legacy name.
    "KRONN_ENCRYPTION_KEK",
    "KRONN_KEK",
];

/// Provider credentials. A child receives one only when it is its own agent's.
pub const PROVIDER_KEYS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "OPENAI_API_KEY",
    "GEMINI_API_KEY",
    "GOOGLE_API_KEY",
    "MISTRAL_API_KEY",
    "OPENROUTER_API_KEY",
    "NVIDIA_API_KEY",
    "LITELLM_API_KEY",
    "LITELLM_MASTER_KEY",
];

/// GitHub variables. Never inherited: only `core::github_connection` adds
/// them, for a project connected to GitHub (design note §4.5, D2).
pub const GITHUB_ENV: &[&str] = &crate::core::github_connection::GITHUB_ENV_NAMES;

/// Inherited by every route. Reviewed list: each group says why a child needs it.
const BASE_NAMES: &[&str] = &[
    // Process essentials: binary lookup, identity, shell, terminal, time zone.
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "COLORTERM",
    "NO_COLOR",
    "TZ",
    "LANG",
    "LANGUAGE",
    // Temporary directories (an agent launch then points them at the project).
    "TMPDIR",
    "TEMP",
    "TMP",
    // Proxies, in both spellings tools read.
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    // TLS trust stores behind a corporate proxy.
    "NODE_EXTRA_CA_CERTS",
    "REQUESTS_CA_BUNDLE",
    "CURL_CA_BUNDLE",
    "GIT_SSL_CAINFO",
    // XDG base directories (CLI configs and caches live there on Linux).
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_CACHE_HOME",
    "XDG_STATE_HOME",
    "XDG_RUNTIME_DIR",
    // Git over SSH. The agent socket stays usable: residual risk, design note §2.
    "SSH_AUTH_SOCK",
    "GIT_SSH",
    "GIT_SSH_COMMAND",
    // Toolchains found through the environment rather than PATH alone.
    "CARGO_HOME",
    "CARGO_TARGET_DIR",
    "RUSTUP_HOME",
    "RUSTUP_TOOLCHAIN",
    "GOPATH",
    "GOROOT",
    "JAVA_HOME",
    "NVM_DIR",
    "NVM_BIN",
    "PNPM_HOME",
    "COREPACK_HOME",
    "VOLTA_HOME",
    "PLAYWRIGHT_BROWSERS_PATH",
    "PYENV_ROOT",
    "VIRTUAL_ENV",
    "CONDA_PREFIX",
    "HOMEBREW_PREFIX",
    // macOS: the encoding CoreFoundation programs expect.
    "__CF_USER_TEXT_ENCODING",
    // Windows: programs fail to start or resolve paths without these.
    "SystemRoot",
    "windir",
    "ComSpec",
    "PATHEXT",
    "USERPROFILE",
    "USERNAME",
    "USERDOMAIN",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "HOMEDRIVE",
    "HOMEPATH",
    "PUBLIC",
    "ALLUSERSPROFILE",
    "COMPUTERNAME",
    "OS",
    "PROCESSOR_ARCHITECTURE",
    "NUMBER_OF_PROCESSORS",
    // Windows: the user's own WSL forwarding list, extended per launch.
    "WSLENV",
];

/// Prefixes inherited by every route: locale, TLS, and npm's own settings (the
/// Docker image sets `NPM_CONFIG_PREFIX`; a token-like npm key is still sealed).
const BASE_PREFIXES: &[&str] = &["LC_", "SSL_CERT_", "NPM_CONFIG_", "npm_config_"];

/// Git's own settings a user may export: identity, SSH, config location,
/// prompts. Repository selectors (`GIT_DIR`, `GIT_WORK_TREE`…) are never
/// inherited; Kronn sets them explicitly where it needs them.
const GIT_NAMES: &[&str] = &[
    "GIT_AUTHOR_NAME",
    "GIT_AUTHOR_EMAIL",
    "GIT_COMMITTER_NAME",
    "GIT_COMMITTER_EMAIL",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_TERMINAL_PROMPT",
    "GIT_ASKPASS",
    "SSH_ASKPASS",
];

/// `gh` and `glab` configuration: where their own login lives and which host
/// they talk to. Their tokens are never inherited (a connected project's comes
/// from `core::github_connection`).
const GIT_HOST_NAMES: &[&str] = &[
    "GH_CONFIG_DIR",
    "GH_HOST",
    "GH_PROMPT_DISABLED",
    "GH_NO_UPDATE_NOTIFIER",
    "GLAB_CONFIG_DIR",
    "GITLAB_HOST",
    "GL_HOST",
];

/// Package managers' own locations: registries, caches, toolchain roots. No
/// registry token: a repository's config file could print it.
const DEPENDENCY_CHECK_NAMES: &[&str] = &[
    "GOPROXY",
    "GOPRIVATE",
    "GONOPROXY",
    "GONOSUMDB",
    "GOSUMDB",
    "GOINSECURE",
    "GOFLAGS",
    "GOMODCACHE",
    "GOCACHE",
    "GOENV",
    "GOTOOLCHAIN",
    "GEM_HOME",
    "GEM_PATH",
    "BUNDLE_USER_HOME",
    "BUNDLE_USER_CONFIG",
    "BUNDLE_APP_CONFIG",
    "BUNDLE_PATH",
    "RBENV_ROOT",
    "RBENV_VERSION",
    "DOTNET_ROOT",
    "DOTNET_CLI_HOME",
    "NUGET_PACKAGES",
    "POETRY_HOME",
    "POETRY_CONFIG_DIR",
    "POETRY_CACHE_DIR",
    "COMPOSER_HOME",
    "COMPOSER_CACHE_DIR",
];

/// Docker's and Compose's own settings (daemon, context, TLS paths, project).
const DOCKER_PREFIXES: &[&str] = &["DOCKER_", "COMPOSE_"];

/// Cloud CLIs an API connection may use to mint its credential (`az`, `gcloud`).
const CREDENTIAL_CLI_PREFIXES: &[&str] = &["AZURE_", "CLOUDSDK_", "AWS_"];
const CREDENTIAL_CLI_NAMES: &[&str] = &["GOOGLE_APPLICATION_CREDENTIALS"];

/// Which agent a launch starts, for its own documented variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentFamily {
    Claude,
    Codex,
    Gemini,
    Copilot,
    Kiro,
    Vibe,
    OpenCode,
    Ollama,
    /// A program Kronn does not know: base allow-list only.
    Other,
}

impl AgentFamily {
    /// From what `try_spawn` receives: the binary, its npx package, and the
    /// provider variable the command builder chose (Vibe runs as `python3`).
    pub fn from_launch(binary: &str, npx_package: Option<&str>, env_key: &str) -> Self {
        let name = Path::new(binary)
            .file_stem()
            .and_then(OsStr::to_str)
            .unwrap_or(binary);
        match (name, npx_package, env_key) {
            (_, Some("@anthropic-ai/claude-code"), _) | ("claude", _, _) => Self::Claude,
            (_, Some("@openai/codex"), _) | ("codex", _, _) => Self::Codex,
            (_, Some("@google/gemini-cli"), _) | ("gemini", _, _) => Self::Gemini,
            (_, Some("@github/copilot"), _) | ("copilot", _, _) => Self::Copilot,
            (_, Some("opencode-ai"), _) | ("opencode", _, _) => Self::OpenCode,
            ("kiro-cli", _, _) => Self::Kiro,
            ("vibe", _, _) | (_, _, "MISTRAL_API_KEY") => Self::Vibe,
            ("ollama", _, _) => Self::Ollama,
            _ => Self::Other,
        }
    }

    pub fn from_agent_type(agent: &crate::models::AgentType) -> Self {
        use crate::models::AgentType;
        match agent {
            AgentType::ClaudeCode => Self::Claude,
            AgentType::Codex => Self::Codex,
            AgentType::GeminiCli => Self::Gemini,
            AgentType::CopilotCli => Self::Copilot,
            AgentType::Kiro => Self::Kiro,
            AgentType::Vibe => Self::Vibe,
            AgentType::OpenCode => Self::OpenCode,
            AgentType::Ollama => Self::Ollama,
            _ => Self::Other,
        }
    }

    /// The variable holding this agent's provider key, as `get_api_key` reads it.
    pub fn provider_key_env(self) -> Option<&'static str> {
        match self {
            Self::Claude => Some("ANTHROPIC_API_KEY"),
            Self::Codex => Some("OPENAI_API_KEY"),
            Self::Gemini => Some("GEMINI_API_KEY"),
            Self::Vibe => Some("MISTRAL_API_KEY"),
            Self::Copilot => Some("GH_TOKEN"),
            _ => None,
        }
    }

    /// Each agent's own documented variables (vendor docs), exact names.
    fn own_names(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &[
                "MAX_THINKING_TOKENS",
                "MAX_MCP_OUTPUT_TOKENS",
                "MCP_TIMEOUT",
                "MCP_TOOL_TIMEOUT",
                "BASH_DEFAULT_TIMEOUT_MS",
                "BASH_MAX_TIMEOUT_MS",
                "BASH_MAX_OUTPUT_LENGTH",
                "USE_BUILTIN_RIPGREP",
                "CLOUD_ML_REGION",
                "GOOGLE_APPLICATION_CREDENTIALS",
            ],
            Self::Copilot => &["GH_HOST"],
            Self::Gemini => &["GOOGLE_API_KEY"],
            _ => &[],
        }
    }

    /// Each agent's own documented variable families.
    fn own_prefixes(self) -> &'static [&'static str] {
        match self {
            // Claude Code: its settings, Anthropic API, Bedrock (AWS) and Vertex.
            Self::Claude => &[
                "CLAUDE_",
                "ANTHROPIC_",
                "DISABLE_",
                "VERTEX_REGION_",
                "AWS_",
            ],
            Self::Codex => &["CODEX_", "OPENAI_"],
            Self::Gemini => &["GEMINI_", "GOOGLE_CLOUD_", "GOOGLE_GENAI_"],
            Self::Copilot => &["COPILOT_"],
            Self::Kiro => &["KIRO_", "AWS_"],
            Self::Vibe => &["MISTRAL_", "VIBE_"],
            Self::OpenCode => &["OPENCODE_"],
            Self::Ollama => &["OLLAMA_"],
            Self::Other => &[],
        }
    }

    fn owns(self, name: &str) -> bool {
        name_in(name, self.own_names()) || has_prefix(name, self.own_prefixes())
    }
}

/// The kind of process being started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildRoute {
    /// An agent CLI, on any of the three routes.
    Agent(AgentFamily),
    /// `POST /api/projects/{id}/exec` and `/api/discussions/{id}/exec`.
    ProjectExec,
    /// A workflow Exec step, its setup command included.
    WorkflowExec,
    /// A Quick Exec collector.
    QuickExec,
    /// A credential CLI an API connection declares (`az`, `gcloud`).
    CredentialCli,
    /// Every `git` process Kronn starts: a repository's hooks, filters and
    /// drivers run inside it, and agents can write repositories.
    Git,
    /// `gh` and `glab`: they start git in the repository themselves.
    GitHost,
    /// A dependency check: package managers read the repository's config.
    DependencyCheck,
    /// `docker` and `docker compose`: Compose interpolates the environment
    /// into a repository's compose file.
    Docker,
    /// Any other program Kronn starts for itself (installers, system probes).
    Tool,
}

impl ChildRoute {
    /// Credentials this route's program legitimately reads: its agent's own
    /// variables, or a credential CLI's cloud configuration.
    fn owns(self, name: &str) -> bool {
        match self {
            Self::Agent(family) => family.owns(name),
            Self::CredentialCli => {
                name_in(name, CREDENTIAL_CLI_NAMES) || has_prefix(name, CREDENTIAL_CLI_PREFIXES)
            }
            Self::Git => name_in(name, GIT_NAMES),
            Self::GitHost => name_in(name, GIT_NAMES) || name_in(name, GIT_HOST_NAMES),
            Self::DependencyCheck => name_in(name, DEPENDENCY_CHECK_NAMES),
            // A prefix grants a family, never a credential inside it.
            Self::Docker => has_prefix(name, DOCKER_PREFIXES) && !looks_secret(name),
            Self::ProjectExec | Self::WorkflowExec | Self::QuickExec | Self::Tool => false,
        }
    }

    /// Whether this route inherits `name` from the backend's environment.
    pub fn inherits(self, name: &str) -> bool {
        if name_in(name, FORBIDDEN) || name_in(name, GITHUB_ENV) {
            return false;
        }
        if is_base(name) {
            return true;
        }
        self.owns(name)
    }
}

/// Whether `name` is on the allow-list every route inherits.
pub fn is_base(name: &str) -> bool {
    name_in(name, BASE_NAMES) || has_prefix(name, BASE_PREFIXES)
}

/// The names a command currently carries (after [`reset`]: what it inherited).
pub fn names_of(command: &std::process::Command) -> std::collections::HashSet<String> {
    command
        .get_envs()
        .filter(|(_, value)| value.is_some())
        .filter_map(|(name, _)| name.to_str().map(str::to_owned))
        .collect()
}

/// Names a launch sets itself although its route may also inherit them; a
/// launch crossing into WSL forwards these (they are per-launch values).
pub const LAUNCH_OVERRIDES: &[&str] = &[
    "TMPDIR",
    "TEMP",
    "TMP",
    "CLAUDE_CODE_BUBBLEWRAP",
    "CLAUDE_CODE_DISABLE_AUTO_MEMORY",
];

/// Whether a launch crossing into WSL forwards `name`: everything the launch
/// set, never what it merely inherited from the Windows side (`inherited`, the
/// names right after [`reset`]), as before the environment was built.
pub fn forwarded_into_wsl(
    name: &str,
    inherited: &std::collections::HashSet<String>,
    launch_set: &[&str],
) -> bool {
    !inherited.contains(name) || name_in(name, LAUNCH_OVERRIDES) || name_in(name, launch_set)
}

/// Names that look like a credential. Inherited or set, such a name reaches a
/// child only when its agent owns it or the caller granted it.
pub fn looks_secret(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "PASSWD",
        "API_KEY",
        "APIKEY",
        "PRIVATE",
        "CREDENTIAL",
        "_KEY",
        "KEK",
    ]
    .iter()
    .any(|needle| upper.contains(needle))
        || upper.contains("AUTHTOKEN")
        // npm's `_auth` (`npm_config__auth`, `…/:_auth`) and any other `AUTH`
        // word; the SSH agent socket is a path, not a credential.
        || (upper != "SSH_AUTH_SOCK"
            && upper
                .split(|c: char| !c.is_ascii_alphanumeric())
                .any(|word| word == "AUTH"))
}

fn name_in(name: &str, list: &[&str]) -> bool {
    if cfg!(windows) {
        list.iter().any(|entry| entry.eq_ignore_ascii_case(name))
    } else {
        list.contains(&name)
    }
}

fn has_prefix(name: &str, prefixes: &[&str]) -> bool {
    prefixes.iter().any(|prefix| {
        if cfg!(windows) {
            name.len() >= prefix.len()
                && name.is_char_boundary(prefix.len())
                && name[..prefix.len()].eq_ignore_ascii_case(prefix)
        } else {
            name.starts_with(prefix)
        }
    })
}

/// The subset of `parent` a route inherits.
pub fn inherited_from(
    route: ChildRoute,
    parent: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    parent
        .into_iter()
        .filter(|(name, _)| name.to_str().is_some_and(|name| route.inherits(name)))
        .collect()
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static PARENT_OVERRIDE: std::cell::RefCell<Option<Vec<(OsString, OsString)>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(any(test, feature = "test-support"))]
struct ParentReset;

#[cfg(any(test, feature = "test-support"))]
impl Drop for ParentReset {
    fn drop(&mut self) {
        PARENT_OVERRIDE.with(|cell| *cell.borrow_mut() = None);
    }
}

/// Runs `body` as if the backend's environment were `parent` (this thread only).
#[cfg(any(test, feature = "test-support"))]
pub fn with_parent_env<T>(parent: &[(&str, &str)], body: impl FnOnce() -> T) -> T {
    let parent = parent
        .iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect();
    PARENT_OVERRIDE.with(|cell| *cell.borrow_mut() = Some(parent));
    let _reset = ParentReset;
    body()
}

/// `tokio::task::spawn_blocking` for work that starts children: under
/// [`with_parent_env`], the blocking thread builds them from the same parent.
pub fn spawn_blocking<T, F>(work: F) -> tokio::task::JoinHandle<T>
where
    F: FnOnce() -> T + Send + 'static,
    T: Send + 'static,
{
    #[cfg(any(test, feature = "test-support"))]
    let work = {
        let parent = PARENT_OVERRIDE.with(|cell| cell.borrow().clone());
        move || {
            PARENT_OVERRIDE.with(|cell| *cell.borrow_mut() = parent);
            let _reset = ParentReset;
            work()
        }
    };
    tokio::task::spawn_blocking(work)
}

fn parent_env() -> Vec<(OsString, OsString)> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(parent) = PARENT_OVERRIDE.with(|cell| cell.borrow().clone()) {
        return parent;
    }
    vars_os()
}

/// One variable of the backend's environment, as the builder sees it
/// (variables withheld from the process environment included).
pub fn parent_var(name: &str) -> Option<OsString> {
    parent_env()
        .into_iter()
        .find_map(|(key, value)| same_name(&key, OsStr::new(name)).then_some(value))
}

/// [`parent_var`] as a string, `None` when absent or not Unicode.
pub fn parent_var_string(name: &str) -> Option<String> {
    parent_var(name).and_then(|value| value.into_string().ok())
}

/// Environment names compare like the platform does: case-insensitively on
/// Windows.
pub fn same_name(left: &OsStr, right: &OsStr) -> bool {
    if cfg!(windows) {
        left.eq_ignore_ascii_case(right)
    } else {
        left == right
    }
}

/// The desktop's withheld variables and whether it withholds at all.
#[derive(Default, Clone)]
pub struct Withheld {
    /// Set once the desktop withholds its environment.
    pub active: bool,
    pub vars: Vec<(OsString, OsString)>,
}

/// Variables moved out of the process environment, kept for the builder
/// and for Kronn's own reads (see [`withhold_process_environment`]).
static WITHHELD: std::sync::Mutex<Withheld> = std::sync::Mutex::new(Withheld {
    active: false,
    vars: Vec::new(),
});

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static WITHHELD_OVERRIDE: std::cell::RefCell<Option<Withheld>> =
        const { std::cell::RefCell::new(None) };
}

/// Runs `body` as if the desktop had withheld `vars` (this thread only).
#[cfg(any(test, feature = "test-support"))]
pub fn with_withheld_env<T>(vars: &[(&str, &str)], body: impl FnOnce() -> T) -> T {
    with_withheld_state(true, vars, body)
}

/// [`with_withheld_env`] with the withholding switched on or not yet.
#[cfg(any(test, feature = "test-support"))]
pub fn with_withheld_state<T>(active: bool, vars: &[(&str, &str)], body: impl FnOnce() -> T) -> T {
    let state = Withheld {
        active,
        vars: vars
            .iter()
            .map(|(name, value)| (OsString::from(name), OsString::from(value)))
            .collect(),
    };
    WITHHELD_OVERRIDE.with(|cell| *cell.borrow_mut() = Some(state));
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            WITHHELD_OVERRIDE.with(|cell| *cell.borrow_mut() = None);
        }
    }
    let _reset = Reset;
    body()
}

/// Run `f` on the withheld state (the test override on this thread, if any).
fn with_state<T>(f: impl FnOnce(&mut Withheld) -> T) -> T {
    if crate::core::test_mode::on() {
        #[cfg(any(test, feature = "test-support"))]
        {
            let mut f = Some(f);
            let overridden = WITHHELD_OVERRIDE.with(|cell| {
                cell.borrow_mut()
                    .as_mut()
                    .map(|state| (f.take().unwrap())(state))
            });
            if let Some(result) = overridden {
                return result;
            }
            let f = f.take().unwrap();
            let mut state = WITHHELD.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut state)
        }
        #[cfg(not(any(test, feature = "test-support")))]
        {
            unreachable!()
        }
    } else {
        let mut state = WITHHELD.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut state)
    }
}

fn withheld() -> Vec<(OsString, OsString)> {
    with_state(|state| state.vars.clone())
}

/// The live environment plus the withheld variables it no longer holds.
pub fn with_withheld(
    mut live: Vec<(OsString, OsString)>,
    withheld: &[(OsString, OsString)],
) -> Vec<(OsString, OsString)> {
    for (name, value) in withheld {
        if !live.iter().any(|(key, _)| same_name(key, name)) {
            live.push((name.clone(), value.clone()));
        }
    }
    live
}

fn withheld_value(name: &OsStr) -> Option<OsString> {
    with_state(|state| {
        state
            .vars
            .iter()
            .find_map(|(key, value)| same_name(key, name).then(|| value.clone()))
    })
}

/// Kronn's own read of one environment variable: the live value, else the
/// one the desktop withheld. Every read in Kronn goes through here (clippy
/// refuses `std::env::var`).
#[allow(clippy::disallowed_methods)] // the one live read
pub fn var<K: AsRef<OsStr>>(name: K) -> Result<String, std::env::VarError> {
    match std::env::var(name.as_ref()) {
        Err(std::env::VarError::NotPresent) => match withheld_value(name.as_ref()) {
            Some(value) => value.into_string().map_err(std::env::VarError::NotUnicode),
            None => Err(std::env::VarError::NotPresent),
        },
        other => other,
    }
}

/// [`var`] for an `OsString`.
#[allow(clippy::disallowed_methods)] // the one live read
pub fn var_os<K: AsRef<OsStr>>(name: K) -> Option<OsString> {
    std::env::var_os(name.as_ref()).or_else(|| withheld_value(name.as_ref()))
}

/// The whole environment as Kronn sees it: live plus withheld.
#[allow(clippy::disallowed_methods)] // the one live read
pub fn vars_os() -> Vec<(OsString, OsString)> {
    with_withheld(std::env::vars_os().collect(), &withheld())
}

/// What a write does to the live process environment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveWrite {
    /// Only the withheld set changes.
    None,
    Set,
}

/// Once the desktop withholds, a name off the webview allow-list is never
/// live: a write only updates the withheld set.
pub fn live_write(state: &Withheld, name: &OsStr) -> LiveWrite {
    if state.active && !webview_keeps(name) {
        LiveWrite::None
    } else {
        LiveWrite::Set
    }
}

/// Kronn's only way to set a variable. Once the desktop withholds its
/// environment, a name off the webview allow-list goes to the withheld set,
/// never live (where the webview helpers would inherit it).
///
/// A live write is allowed only before any thread exists: `setenv` races C
/// code reading the environment (glib, WebKitGTK, `getaddrinfo`) without
/// Rust's lock. After start, use [`set_overlay_var`].
#[allow(clippy::disallowed_methods)] // the one live write
pub fn set_var<K: AsRef<OsStr>, V: AsRef<OsStr>>(name: K, value: V) {
    let (name, value) = (name.as_ref(), value.as_ref());
    let write = with_state(|state| {
        state.vars.retain(|(key, _)| !same_name(key, name));
        let write = live_write(state, name);
        if write == LiveWrite::None {
            state.vars.push((name.to_os_string(), value.to_os_string()));
        }
        write
    });
    if write == LiveWrite::Set {
        std::env::set_var(name, value);
    }
}

/// A value for Kronn's own reads and for child routes, never written to the
/// live environment: safe once threads run (`KRONN_BACKEND_URL`).
pub fn set_overlay_var<K: AsRef<OsStr>, V: AsRef<OsStr>>(name: K, value: V) {
    let (name, value) = (name.as_ref(), value.as_ref());
    with_state(|state| {
        state.vars.retain(|(key, _)| !same_name(key, name));
        state.vars.push((name.to_os_string(), value.to_os_string()));
    });
}

/// Kronn's only way to remove a variable: live and withheld alike. The live
/// removal happens only when the name is live; the same before-threads
/// contract as [`set_var`] applies to it.
#[allow(clippy::disallowed_methods)] // the one live write
pub fn remove_var<K: AsRef<OsStr>>(name: K) {
    let name = name.as_ref();
    with_state(|state| state.vars.retain(|(key, _)| !same_name(key, name)));
    if std::env::var_os(name).is_some() {
        std::env::remove_var(name);
    }
}

/// Whether a process-environment name is a credential.
fn is_credential(name: &str) -> bool {
    name_in(name, FORBIDDEN)
        || name_in(name, PROVIDER_KEYS)
        || name_in(name, GITHUB_ENV)
        || looks_secret(name)
}

/// What the desktop process keeps in its live environment, and so what the
/// system webview helpers (WebKitGTK, WebView2) inherit: the base allow-list,
/// display and session plumbing, toolkit and runtime settings. Never a
/// credential, never a Kronn setting (Kronn reads those through [`var`]).
const WEBVIEW_NAMES: &[&str] = &[
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "WAYLAND_SOCKET",
    "XAUTHORITY",
    "DBUS_SESSION_BUS_ADDRESS",
    "DBUS_SYSTEM_BUS_ADDRESS",
    "DESKTOP_SESSION",
    "SESSION_MANAGER",
    "XMODIFIERS",
    "NO_AT_BRIDGE",
    "LD_LIBRARY_PATH",
    "APPDIR",
    "APPIMAGE",
    "ARGV0",
    "OWD",
    "SNAP",
];
const WEBVIEW_PREFIXES: &[&str] = &[
    "XDG_",
    "GDK_",
    "GTK_",
    "GIO_",
    "GSETTINGS_",
    "GST_",
    "WEBKIT_",
    "WEBVIEW2_",
    "LIBGL_",
    "MESA_",
    "__GL",
    "__EGL",
    "QT_",
    "AT_SPI_",
    "PULSE_",
    "SNAP_",
    "FLATPAK_",
    "TAURI_",
    "RUST_",
    "DYLD_",
];

/// Whether the desktop keeps `name` in its live environment.
pub fn webview_keeps(name: &OsStr) -> bool {
    let Some(name) = name.to_str() else {
        return false; // not valid Unicode: withheld like a credential
    };
    let listed =
        is_base(name) || name_in(name, WEBVIEW_NAMES) || has_prefix(name, WEBVIEW_PREFIXES);
    listed && !is_credential(name)
}

/// Remove from this process's environment every variable `keep` refuses.
#[allow(clippy::disallowed_methods)] // reads the live environment it empties
pub fn take_process_environment_where(keep: impl Fn(&OsStr) -> bool) -> Vec<(OsString, OsString)> {
    let held: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| !keep(name))
        .collect();
    for (name, _) in &held {
        std::env::remove_var(name);
    }
    held
}

/// The variables [`withhold_process_environment`] moved out (none elsewhere).
pub fn withheld_variables() -> Vec<(OsString, OsString)> {
    withheld()
}

/// Desktop: keep only the webview allow-list in the process environment, so
/// processes the system starts for the app (WebKitGTK and WebView2 helpers)
/// never inherit a credential, whatever its name. Child routes and Kronn's
/// own reads ([`var`], [`parent_var`]) still see every withheld variable.
/// Call before any thread exists: removing a variable is not thread-safe.
pub fn withhold_process_environment() {
    withhold_where(webview_keeps);
}

/// Withhold every live variable `keep` refuses, merged into the withheld set
/// (a later call never drops what an earlier one, or [`set_var`], put there),
/// and route later writes of such names to the set.
pub fn withhold_where(keep: impl Fn(&OsStr) -> bool) {
    let held = take_process_environment_where(keep);
    with_state(|state| {
        state.active = true;
        for (name, value) in held {
            state.vars.retain(|(key, _)| !same_name(key, &name));
            state.vars.push((name, value));
        }
    });
}

/// Remove from a built command every credential it carries: provider keys,
/// GitHub variables and any secret-looking name, owned by its route or not.
pub fn drop_credentials(command: &mut std::process::Command) {
    let names: Vec<OsString> = command
        .get_envs()
        .filter(|(_, value)| value.is_some())
        .map(|(name, _)| name.to_os_string())
        .filter(|name| name.to_str().is_none_or(is_credential))
        .collect();
    for name in names {
        command.env_remove(name);
    }
}

/// The backend's variables whose name starts with one of `prefixes` and that
/// do not look like a credential.
pub fn parent_vars_with_prefixes(prefixes: &[&str]) -> Vec<(OsString, OsString)> {
    parent_env()
        .into_iter()
        .filter(|(name, _)| {
            name.to_str()
                .is_some_and(|name| has_prefix(name, prefixes) && !looks_secret(name))
        })
        .collect()
}

/// Empty the child's environment and give it what its route inherits. Call
/// before setting any per-launch value.
pub fn reset(command: &mut std::process::Command, route: ChildRoute) {
    command.env_clear();
    command.envs(inherited_from(route, parent_env()));
}

/// Drop what no child may hold, whatever set it: the forbidden names, other
/// agents' provider keys, and secret-looking names neither owned by the route's
/// agent nor in `granted`. Names in `granted` ending with `*` are prefixes.
pub fn seal(command: &mut std::process::Command, route: ChildRoute, granted: &[&str]) {
    let is_granted = |name: &str| {
        granted.iter().any(|grant| match grant.strip_suffix('*') {
            Some(prefix) => has_prefix(name, &[prefix]),
            None => name_in(name, &[grant]),
        })
    };
    let refused: Vec<OsString> = command
        .get_envs()
        .filter_map(|(name, value)| value.map(|_| name.to_os_string()))
        .filter(|name| {
            let Some(name) = name.to_str() else {
                return true;
            };
            if name_in(name, FORBIDDEN) {
                return true;
            }
            let owned = route.owns(name);
            if name_in(name, PROVIDER_KEYS) {
                return !owned && !is_granted(name);
            }
            looks_secret(name) && !owned && !is_granted(name)
        })
        .collect();
    for name in refused {
        command.env_remove(name);
    }
}

/// The values one agent launch adds on top of its inherited environment.
#[derive(Default, Clone, Copy)]
pub struct AgentLaunch<'a> {
    pub discussion_id: Option<&'a str>,
    pub task_worker: Option<&'a TaskWorkerBridgeContext>,
    pub room_agent: Option<&'a RoomAgentBridgeContext>,
    pub workflow_step: Option<&'a WorkflowStepBridgeContext>,
    /// The audit run this agent works for (KT-1324): everything it starts
    /// carries the run's tag, so boot can stop it after a backend stop.
    pub audit_run: Option<&'a str>,
    /// The scoped bridge token minted for this launch (layer B).
    pub bridge_token: Option<&'a str>,
    /// This agent's provider key: `(variable, value)`.
    pub api_key: Option<(&'a str, &'a str)>,
    /// KT-2487 — Claude Code starts its own sandbox, which binds Unix sockets
    /// under `TMPDIR`: a deep work directory gets a short one ([`agent_tmpdir`]).
    pub sandbox_sockets: bool,
}

impl AgentLaunch<'_> {
    /// Names a sealed agent launch keeps although they look like secrets.
    pub fn granted(&self) -> Vec<&str> {
        let mut granted = vec![BRIDGE_TOKEN_ENV, "KRONN_MCP_*"];
        if let Some((name, _)) = self.api_key {
            granted.push(name);
        }
        granted
    }
}

/// KT-2487 — the longest `TMPDIR` an agent gets. Claude Code's sandbox puts
/// its bridge sockets there, and a socket path holds 104 bytes on macOS, 108
/// on Linux: a longer one fails it ("Failed to create bridge sockets").
pub const AGENT_TMPDIR_MAX_BYTES: usize = 60;

/// The folder under which an agent whose work directory is too deep gets its
/// short temporary directory.
#[cfg(unix)]
const SHORT_TMP_BASE: &str = "/tmp";

/// The temporary directory of an agent launched in `work_dir`, created: beside
/// the project, so an agent's rename from a temp file into the work tree never
/// crosses devices (EXDEV under Docker VirtioFS). Only a launch whose sandbox
/// binds sockets there (`sandbox_sockets`) gets a private short one when that
/// path is too long for a socket (a run or lane worktree).
pub fn agent_tmpdir(work_dir: &Path, sandbox_sockets: bool) -> std::path::PathBuf {
    let beside = work_dir.join(".kronn/tmp");
    #[cfg(unix)]
    if sandbox_sockets && beside.as_os_str().len() > AGENT_TMPDIR_MAX_BYTES {
        match short_agent_tmpdir(Path::new(SHORT_TMP_BASE), work_dir, &FALLBACK_TMP) {
            Ok(short) => return short,
            Err(error) => tracing::warn!(
                "no short temporary directory for the agent in {}: {error}; its sandbox \
                 may fail to start",
                work_dir.display()
            ),
        }
    }
    // KT-2131 — made without following a link a worker planted on the way.
    #[cfg(unix)]
    let _ = crate::core::rooted_fd::Dir::open_path(work_dir, Path::new(".kronn/tmp"), true);
    #[cfg(not(unix))]
    let _ = std::fs::create_dir_all(&beside);
    beside
}

/// The folder made when `/tmp/kronn-<uid>` is refused, kept for this process.
#[cfg(unix)]
static FALLBACK_TMP: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// `<base>/kronn-<uid>/<fingerprint of work_dir>`: the user's own folder
/// (0700) keeps other users out, one folder per work directory keeps agents
/// apart as `.kronn/tmp` did. Anyone can create that name first in `/tmp`: when
/// it is not the user's own private folder, one with a random name replaces it.
#[cfg(unix)]
fn short_agent_tmpdir(
    base: &Path,
    work_dir: &Path,
    fallback: &std::sync::Mutex<Option<String>>,
) -> std::io::Result<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    // As it resolves: a sandbox matches the real path (`/tmp` is a link on macOS).
    let base = base.canonicalize()?;
    // SAFETY: geteuid has no precondition and cannot fail.
    let uid = unsafe { libc::geteuid() };
    let digest = Sha256::digest(work_dir.as_os_str().as_encoded_bytes());
    let name: String = digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let user = format!("kronn-{uid}");
    let refused = match private_tmp_child(&base, &user, &name, uid) {
        Ok(dir) => return Ok(dir),
        Err(error) => error,
    };
    let mut kept = fallback
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(made) = kept.as_deref() {
        if let Ok(dir) = private_tmp_child(&base, made, &name, uid) {
            return Ok(dir);
        }
    }
    tracing::warn!(
        "{} cannot hold the agents' temporary files ({refused}); a private folder replaces it \
         until Kronn restarts. Remove it, or ask its owner to",
        base.join(&user).display()
    );
    let made = format!("kronn-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    crate::core::rooted_fd::Dir::open_under(&base, &[], false)?
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?
        .create_new_child(&made)?;
    let dir = private_tmp_child(&base, &made, &name, uid)?;
    *kept = Some(made);
    Ok(dir)
}

/// `<base>/<folder>/<name>`, created. Owner and mode are read on the opened
/// folders themselves: their names could change between a check and its use.
#[cfg(unix)]
fn private_tmp_child(
    base: &Path,
    folder: &str,
    name: &str,
    uid: u32,
) -> std::io::Result<std::path::PathBuf> {
    let dir = base.join(folder).join(name);
    if dir.as_os_str().len() > AGENT_TMPDIR_MAX_BYTES {
        return Err(std::io::Error::other(format!(
            "{} is too long",
            dir.display()
        )));
    }
    let private = |opened: &crate::core::rooted_fd::Dir, shown: &Path| {
        let stat = opened.stat_self()?;
        if stat.owner == uid && stat.mode & 0o077 == 0 {
            return Ok(());
        }
        Err(std::io::Error::other(format!(
            "{} is not a folder only this user can open",
            shown.display()
        )))
    };
    let parent = crate::core::rooted_fd::Dir::open_under(base, &[folder], true)?
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    private(&parent, &base.join(folder))?;
    private(&parent.create_child(name)?, &dir)?;
    Ok(dir)
}

/// Apply one agent launch's own values: its temporary directory
/// ([`agent_tmpdir`]), room and workflow contexts, backend URL, bridge token
/// and key. `backend_url` is resolved by the caller (WSL-aware on the direct
/// route). The caller also keeps `.kronn/tmp/` out of `git status`
/// (`mcp_scanner::ensure_local_exclude`).
pub fn apply_agent_launch(
    command: &mut std::process::Command,
    work_dir: &Path,
    launch: &AgentLaunch<'_>,
    backend_url: Option<String>,
) -> Result<(), String> {
    let agent_tmpdir = agent_tmpdir(work_dir, launch.sandbox_sockets);
    command.env("TMPDIR", &agent_tmpdir);
    command.env("TEMP", &agent_tmpdir);
    command.env("TMP", &agent_tmpdir);

    if let Some(discussion_id) = launch.discussion_id {
        command.env("KRONN_DISCUSSION_ID", discussion_id);
    }
    if let Some(url) = backend_url {
        command.env("KRONN_BACKEND_URL", url);
    }
    if let Some(context) = launch.task_worker {
        let encoded = serde_json::to_string(context)
            .map_err(|error| format!("Unable to encode task worker context: {error}"))?;
        command.env("KRONN_TASK_WORKER_CONTEXT", encoded);
        // KT-1266 — what the worker starts carries its dispatch, so it can be
        // stopped when the dispatch ends wherever it ran in the process tree.
        command.env(
            crate::core::dispatch_reaper::DISPATCH_ENV,
            &context.dispatch_job_id,
        );
    }
    // KT-1324 — an audit run's agent is stopped by its run's tag at boot.
    if let (Some(run_id), None) = (launch.audit_run, launch.task_worker) {
        command.env(
            crate::core::dispatch_reaper::DISPATCH_ENV,
            crate::core::dispatch_reaper::audit_run_tag(run_id),
        );
    }
    // A worker's capability excludes the room and step identities.
    if launch.task_worker.is_none() {
        if let Some(context) = launch.room_agent {
            let encoded = serde_json::to_string(context)
                .map_err(|error| format!("Unable to encode room agent context: {error}"))?;
            command.env("KRONN_ROOM_AGENT_CONTEXT", encoded);
        }
        if let Some(context) = launch.workflow_step {
            let encoded = serde_json::to_string(context)
                .map_err(|error| format!("Unable to encode workflow step context: {error}"))?;
            command.env("KRONN_WORKFLOW_STEP_CONTEXT", encoded);
        }
    }
    if let Some(token) = launch.bridge_token {
        command.env(BRIDGE_TOKEN_ENV, token);
    }
    if let Some((name, value)) = launch.api_key {
        command.env(name, value);
    }
    Ok(())
}

/// A command that may push or call `gh` (Exec step, its setup, a workspace
/// hook): the built environment plus `github_env`, the project's GitHub
/// variables from `core::github_connection::env_for_launch` (empty when the
/// project is not connected or there is no project).
pub fn isolate_with_github(
    command: &mut std::process::Command,
    route: ChildRoute,
    github_env: &[(String, String)],
) {
    reset(command, route);
    crate::core::github_connection::apply_launch_env(command, github_env);
    seal(command, route, GITHUB_ENV);
}

/// [`isolate_with_github`] plus per-launch values the step itself sets, such
/// as where an approved-script step's worktree and copy are (KT-918).
pub fn isolate_with_github_and_values(
    command: &mut std::process::Command,
    route: ChildRoute,
    github_env: &[(String, String)],
    values: &[(&str, &OsStr)],
) {
    reset(command, route);
    crate::core::github_connection::apply_launch_env(command, github_env);
    for (name, value) in values {
        command.env(name, value);
    }
    seal(command, route, GITHUB_ENV);
}

/// [`isolate_with_github_and_values`] plus a workflow's `KRONN_REF_<NAME>`
/// ids (KT-1448), set after the seal: an id is never a secret, whatever its
/// ref is called (`KRONN_REF_API_KEY`).
pub fn isolate_with_github_values_and_refs(
    command: &mut std::process::Command,
    route: ChildRoute,
    github_env: &[(String, String)],
    values: &[(&str, &OsStr)],
    refs: &[(String, String)],
) {
    isolate_with_github_and_values(command, route, github_env, values);
    for (name, id) in refs {
        if name.starts_with("KRONN_REF_") && !name_in(name, FORBIDDEN) {
            command.env(name, id);
        }
    }
}

/// Reset + seal for a child that adds nothing of its own (exec routes, Quick
/// Exec, credential CLIs).
pub fn isolate(command: &mut std::process::Command, route: ChildRoute) {
    reset(command, route);
    seal(command, route, &[]);
}

/// Test helpers shared by the spawn sites' environment tests.
#[cfg(any(all(test, feature = "full-tests"), feature = "test-support"))]
#[allow(clippy::disallowed_methods)] // test fixtures: a planted variable, a probe script
pub mod probe {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    /// Never inherited by any route: what a leak test plants in the parent.
    pub const SECRET_NAMES: &[&str] = &[
        "KRONN_AUTH_TOKEN",
        "KRONN_ENCRYPTION_KEK",
        "ANTHROPIC_API_KEY",
        "OPENAI_API_KEY",
        "KRONN_SPAWN_SENTINEL_API_KEY",
        "GH_TOKEN",
        "GITLAB_TOKEN",
        "DOCKER_AUTH_TOKEN",
    ];

    /// Also put the sentinel in the real process environment, so a command
    /// that skips the builder and inherits it fails the dump assertions.
    pub fn plant_real_sentinel() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| std::env::set_var("KRONN_SPAWN_SENTINEL_API_KEY", "sentinel-real"));
    }

    /// A backend environment: `path` plus every name of [`SECRET_NAMES`].
    pub fn parent_with_secrets(path: &str, home: &str) -> Vec<(String, String)> {
        let mut parent = vec![
            ("PATH".to_string(), path.to_string()),
            ("HOME".to_string(), home.to_string()),
        ];
        parent.extend(
            SECRET_NAMES
                .iter()
                .map(|name| (name.to_string(), format!("sentinel-{name}"))),
        );
        parent
    }

    /// Run `body` with [`parent_with_secrets`] as the backend's environment.
    pub fn with_secret_parent<T>(path: &str, home: &str, body: impl FnOnce() -> T) -> T {
        let parent = parent_with_secrets(path, home);
        let borrowed: Vec<(&str, &str)> = parent
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str()))
            .collect();
        super::with_parent_env(&borrowed, body)
    }

    /// What a command will hand its child, by name.
    pub fn env_of(command: &std::process::Command) -> BTreeMap<String, String> {
        command
            .get_envs()
            .filter_map(|(name, value)| {
                value.map(|value| {
                    (
                        name.to_string_lossy().into_owned(),
                        value.to_string_lossy().into_owned(),
                    )
                })
            })
            .collect()
    }

    /// The command was built (its PATH comes from the builder) and carries
    /// none of [`SECRET_NAMES`] except those in `allowed`.
    pub fn assert_built_without_secrets(
        command: &std::process::Command,
        expected_path: &str,
        allowed: &[&str],
    ) {
        let env = env_of(command);
        assert_eq!(
            env.get("PATH").map(String::as_str),
            Some(expected_path),
            "the environment was not built: {env:?}"
        );
        for name in SECRET_NAMES {
            if !allowed.contains(name) {
                assert!(!env.contains_key(*name), "{name} reached the child");
            }
        }
    }

    /// A fake `name` in `dir` that writes its environment to the returned file.
    #[cfg(unix)]
    pub fn env_dumping_program(dir: &Path, name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let out = dir.join(format!("{name}.env"));
        let script = dir.join(name);
        std::fs::write(
            &script,
            format!("#!/bin/sh\n/usr/bin/env > '{}'\n", out.display()),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The first exec of a fresh file can take seconds on a loaded machine
        // (macOS scans it); pay it here, outside the deadline under test.
        let warmed = std::process::Command::new(&script).status().unwrap();
        assert!(warmed.success(), "{} did not run", script.display());
        std::fs::remove_file(&out).unwrap();
        out
    }

    /// A PATH holding git only, plus each `(name, script)` as a shell program
    /// in `dir`: a forge CLI that answers as a test says.
    #[cfg(unix)]
    pub fn path_with_git(dir: &Path, programs: &[(&str, &str)]) -> String {
        use std::os::unix::fs::PermissionsExt;
        let git = std::env::split_paths(&super::var_os("PATH").unwrap_or_default())
            .map(|folder| folder.join("git"))
            .find(|path| path.is_file())
            .expect("git on PATH");
        std::os::unix::fs::symlink(git, dir.join("git")).unwrap();
        for (name, script) in programs {
            let program = dir.join(name);
            std::fs::write(&program, format!("#!/bin/sh\n{script}\n")).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        dir.display().to_string()
    }

    /// The environment a fake program recorded, by name.
    pub fn read_dump(out: &Path) -> BTreeMap<String, String> {
        std::fs::read_to_string(out)
            .unwrap_or_else(|error| panic!("{} was not written: {error}", out.display()))
            .lines()
            .filter_map(|line| line.split_once('='))
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect()
    }

    /// No name of [`SECRET_NAMES`] (except `allowed`) in a recorded environment.
    pub fn assert_dump_without_secrets(env: &BTreeMap<String, String>, allowed: &[&str]) {
        for name in SECRET_NAMES {
            if !allowed.contains(name) {
                assert!(
                    !env.contains_key(*name),
                    "{name} reached the child: {env:?}"
                );
            }
        }
    }
}

#[cfg(all(test, unix, feature = "full-tests"))] // unix sockets, chmod mode bits and symlinks
mod agent_tmpdir_tests {
    use super::*;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    /// A folder whose path stays short whatever the host's `TMPDIR`.
    fn short_base() -> tempfile::TempDir {
        tempfile::Builder::new()
            .prefix("k")
            .tempdir_in(SHORT_TMP_BASE)
            .unwrap()
    }

    // KT-2487 — Claude Code's sandbox binds its bridge sockets under TMPDIR:
    // in a run worktree the path passed what a socket holds, and the
    // agent's Bash never ran.
    #[test]
    fn an_agent_in_a_deep_worktree_gets_a_tmpdir_its_sandbox_sockets_fit_in() {
        let project = tempfile::tempdir().unwrap();
        let work_dir = project
            .path()
            .join(".kronn/worktrees/review-the-pull-request--0f8e2c4a-91d3-4b7e-a5c6-2d9f1e3b7a40");
        std::fs::create_dir_all(&work_dir).unwrap();
        let mut command = std::process::Command::new("claude");
        command.env_clear();
        let launch = AgentLaunch {
            sandbox_sockets: true,
            ..Default::default()
        };
        apply_agent_launch(&mut command, &work_dir, &launch, None).unwrap();
        let env: std::collections::BTreeMap<_, _> = command
            .get_envs()
            .filter_map(|(name, value)| Some((name.to_os_string(), value?.to_os_string())))
            .collect();
        let tmpdir = std::path::PathBuf::from(&env[OsStr::new("TMPDIR")]);
        assert_eq!(env[OsStr::new("TEMP")], tmpdir.as_os_str());
        assert_eq!(env[OsStr::new("TMP")], tmpdir.as_os_str());
        // As Claude Code names them: a prefix and a random part.
        let socket = tmpdir.join("claude-http-6f1c0b9e2d4a8f73.sock");
        let listener = std::os::unix::net::UnixListener::bind(&socket);
        assert!(listener.is_ok(), "{socket:?}: {listener:?}");
        assert!(
            tmpdir.as_os_str().len() <= AGENT_TMPDIR_MAX_BYTES,
            "{tmpdir:?}"
        );
        let meta = std::fs::symlink_metadata(&tmpdir).unwrap();
        assert!(meta.is_dir());
        assert_eq!(meta.permissions().mode() & 0o777, 0o700);
        let parent = std::fs::symlink_metadata(tmpdir.parent().unwrap()).unwrap();
        assert_eq!(parent.permissions().mode() & 0o777, 0o700);
        assert_eq!(parent.uid(), meta.uid());
        // The same work directory finds the same folder at its next launch.
        assert_eq!(agent_tmpdir(&work_dir, true), tmpdir);
        drop(listener);
        std::fs::remove_dir_all(&tmpdir).unwrap();
    }

    #[test]
    fn a_short_work_dir_keeps_its_tmpdir_beside_the_project() {
        let base = short_base();
        let work_dir = base.path().join("p");
        std::fs::create_dir(&work_dir).unwrap();
        let tmpdir = agent_tmpdir(&work_dir, true);
        assert_eq!(tmpdir, work_dir.join(".kronn/tmp"));
        assert!(tmpdir.is_dir());
    }

    // An agent with no sandbox of its own keeps its temp files beside the
    // project, however deep: a rename into the work tree stays on one device
    // (a Docker bind mount would refuse it across, EXDEV).
    #[test]
    fn another_launch_in_a_deep_worktree_keeps_its_tmpdir_on_the_project_volume() {
        let project = tempfile::tempdir().unwrap();
        let work_dir = project
            .path()
            .join(".kronn/worktrees/review-the-pull-request--0f8e2c4a-91d3-4b7e-a5c6-2d9f1e3b7a40");
        std::fs::create_dir_all(&work_dir).unwrap();
        let mut command = std::process::Command::new("codex");
        command.env_clear();
        apply_agent_launch(&mut command, &work_dir, &AgentLaunch::default(), None).unwrap();
        let tmpdir = command
            .get_envs()
            .find(|(name, _)| *name == "TMPDIR")
            .and_then(|(_, value)| value)
            .map(std::path::PathBuf::from)
            .unwrap();
        assert_eq!(tmpdir, work_dir.join(".kronn/tmp"));
        let temp = tmpdir.join("report.md.partial");
        std::fs::write(&temp, "done").unwrap();
        let target = work_dir.join("report.md");
        std::fs::rename(&temp, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "done");
        assert_eq!(
            std::fs::metadata(&tmpdir).unwrap().dev(),
            std::fs::metadata(&work_dir).unwrap().dev()
        );
    }

    #[test]
    fn each_work_dir_has_a_short_tmpdir_of_its_own() {
        let base = short_base();
        let kept = std::sync::Mutex::new(None);
        let short = |work: &str| short_agent_tmpdir(base.path(), Path::new(work), &kept).unwrap();
        let first = short("/repo/.kronn/worktrees/a");
        let second = short("/repo/.kronn/worktrees/b");
        assert_ne!(first, second);
        assert_eq!(first.parent(), second.parent());
        assert_eq!(short("/repo/.kronn/worktrees/a"), first);
        assert_eq!(*kept.lock().unwrap(), None);
    }

    // The folder lies in a temp root every user writes: one that another
    // user made, opened to others, or a link planted there is never used. The
    // agent still gets a private folder its sockets fit in (KT-2596).
    #[test]
    fn a_refused_tmpdir_folder_is_replaced_by_a_private_one() {
        let base = short_base();
        let real = base.path().canonicalize().unwrap();
        let uid = unsafe { libc::geteuid() };
        let user = real.join(format!("kronn-{uid}"));
        let work = Path::new("/repo/.kronn/worktrees/a");
        let mode = |bits| std::fs::Permissions::from_mode(bits);
        let kept = std::sync::Mutex::new(None);
        let replaced = |case: &str| {
            let dir = short_agent_tmpdir(base.path(), work, &kept).unwrap();
            let parent = dir.parent().unwrap();
            assert_ne!(parent, user, "{case}");
            assert_eq!(parent.parent(), Some(real.as_path()), "{case}");
            for folder in [parent, &dir] {
                let meta = std::fs::symlink_metadata(folder).unwrap();
                assert!(meta.is_dir(), "{case}");
                assert_eq!((meta.uid(), meta.mode() & 0o777), (uid, 0o700), "{case}");
            }
            assert!(dir.as_os_str().len() <= AGENT_TMPDIR_MAX_BYTES, "{case}");
            dir
        };

        std::fs::create_dir(&user).unwrap();
        std::fs::set_permissions(&user, mode(0o755)).unwrap();
        let first = replaced("open to others");
        assert_eq!(std::fs::read_dir(&user).unwrap().count(), 0);
        assert_eq!(replaced("asked again"), first, "one folder per process");
        // Swept from the temp root while Kronn runs.
        std::fs::remove_dir_all(first.parent().unwrap()).unwrap();
        std::fs::remove_dir(&user).unwrap();

        let elsewhere = real.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::set_permissions(&elsewhere, mode(0o700)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &user).unwrap();
        replaced("a link");
        std::fs::remove_file(&user).unwrap();

        // The work directory's own folder, swapped for a link.
        let dir = short_agent_tmpdir(base.path(), work, &kept).unwrap();
        assert_eq!(dir.parent(), Some(user.as_path()));
        std::fs::remove_dir(&dir).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &dir).unwrap();
        replaced("a link inside");
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
    }

    // Private to its owner, but that owner is someone else.
    #[test]
    fn a_tmpdir_folder_of_another_user_is_refused() {
        let base = short_base();
        let real = base.path().canonicalize().unwrap();
        let uid = unsafe { libc::geteuid() };
        assert!(private_tmp_child(&real, "kronn-x", "a", uid).is_ok());
        std::fs::remove_dir(real.join("kronn-x/a")).unwrap();
        let refused = private_tmp_child(&real, "kronn-x", "a", uid + 1).unwrap_err();
        assert!(refused.to_string().contains("only this user"), "{refused}");
        assert!(!real.join("kronn-x/a").exists());
    }
}
