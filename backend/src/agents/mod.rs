use crate::models::{AgentDetection, AgentType, AppConfig, ShadowedInstall, TokensConfig};
use anyhow::Result;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;

/// Run a shell command cross-platform (sh on Unix, cmd on Windows)
async fn run_shell_cmd(cmd: &str) -> Result<std::process::Output> {
    #[cfg(unix)]
    {
        Ok(crate::core::cmd::tool_cmd("sh")
            .args(["-c", cmd])
            .output()
            .await?)
    }
    #[cfg(windows)]
    {
        Ok(crate::core::cmd::tool_cmd("cmd")
            .args(["/C", cmd])
            .output()
            .await?)
    }
}

pub use kronn_models::agents::activity;
pub mod http_diagnostics;
pub mod idle_watchdog;
pub mod login;
pub mod media_asset_url;
pub use kronn_models::agents::media_capabilities;
pub mod media_worker;
pub mod provenance;
pub use kronn_models::agents::run_progress;
pub use kronn_repository::agents::tool_trace;
pub mod vision;
pub mod wsl;

#[derive(Clone, Debug, Default)]
pub struct RuntimeProbe {
    available: bool,
    pub command: Vec<String>,
    pub version: Option<String>,
}

type RuntimeCache = Mutex<HashMap<(Vec<String>, std::path::PathBuf), (RuntimeProbe, Instant)>>;
static RUNTIME_CACHE: std::sync::LazyLock<RuntimeCache> =
    std::sync::LazyLock::new(|| Mutex::new(HashMap::new()));

/// How long to cache a runtime probe result
const RUNTIME_CACHE_TTL_SECS: u64 = 300; // 5 minutes

struct AgentDef<'a> {
    name: &'static str,
    agent_type: AgentType,
    binary: &'a str,
    origin: &'static str,
    install_cmd: &'static str,
}

/// Use the native installer for each OS; the vendor shell script supports Linux only.
#[cfg(target_os = "macos")]
const OLLAMA_INSTALL: &str = "brew upgrade ollama || brew install ollama";
#[cfg(target_os = "windows")]
const OLLAMA_INSTALL: &str = "winget install Ollama.Ollama";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
const OLLAMA_INSTALL: &str = "curl -fsSL https://ollama.com/install.sh | sh";

const KNOWN_AGENTS: &[AgentDef] = &[
    AgentDef {
        name: "Claude Code",
        agent_type: AgentType::ClaudeCode,
        binary: "claude",
        origin: "US",
        install_cmd: "npm install -g @anthropic-ai/claude-code",
    },
    AgentDef {
        name: "Codex",
        agent_type: AgentType::Codex,
        binary: "codex",
        origin: "US",
        install_cmd: "npm install -g @openai/codex",
    },
    AgentDef {
        name: "OpenCode",
        agent_type: AgentType::OpenCode,
        binary: "opencode",
        origin: "OpenCode",
        install_cmd: "npm install -g opencode-ai",
    },
    AgentDef {
        name: "Vibe",
        agent_type: AgentType::Vibe,
        binary: "vibe",
        origin: "EU",
        install_cmd: "uv tool install mistral-vibe",
    },
    AgentDef {
        name: "Gemini CLI",
        agent_type: AgentType::GeminiCli,
        binary: "gemini",
        origin: "US",
        install_cmd: "npm install -g @google/gemini-cli",
    },
    AgentDef {
        name: "Kiro",
        agent_type: AgentType::Kiro,
        binary: "kiro-cli",
        origin: "US",
        install_cmd: "curl -fsSL https://cli.kiro.dev/install | bash",
    },
    AgentDef {
        name: "GitHub Copilot",
        agent_type: AgentType::CopilotCli,
        binary: "copilot",
        origin: "US",
        install_cmd: "npm install -g @github/copilot",
    },
    AgentDef {
        name: "Ollama",
        agent_type: AgentType::Ollama,
        binary: "ollama",
        origin: "US",
        install_cmd: OLLAMA_INSTALL,
    },
    // Like Ollama, this is a server: the binary being present means
    // "installed", not "reachable" — the health endpoint reports the latter.
    //
    // The fastapi bound is not cosmetic. litellm 1.95.0 declares
    // `fastapi<1.0,>=0.136.3`, but 0.140 dropped `get_flat_dependant`, which
    // its proxy imports — resolving to the newest allowed version installs a
    // proxy that dies on startup. Pin until upstream tightens its own range.
    AgentDef {
        name: "LiteLLM",
        agent_type: AgentType::LiteLlm,
        binary: "litellm",
        origin: "US",
        install_cmd: "uv tool install 'litellm[proxy]' --with 'fastapi<0.140'",
    },
    // NVIDIA is reached over HTTPS with an API key: there is nothing to install
    // and no binary to resolve. `binary` and `install_cmd` are empty on purpose
    // so the detector reports it as remote rather than "missing" (KT-337).
    AgentDef {
        name: "NVIDIA",
        agent_type: AgentType::Nvidia,
        binary: "",
        origin: "US",
        install_cmd: "",
    },
];

/// Binaries that must NEVER be resolved from the host-mounted bin directory
/// when running in a Linux container on a macOS host. The host-mounted
/// binaries are Darwin (Mach-O) and will fail to execute under `exec()` in
/// the container; `entrypoint.sh` re-installs Linux versions via npm/curl.
///
/// Keep this list in sync with `entrypoint.sh`. The
/// `cross_agent_macos_skip_covers_npm_agents` test enforces that every
/// `npm install`-style agent is present here.
pub const MACOS_HOST_BIN_SKIP: &[&str] = &[
    "claude", "codex", "opencode", "gemini", "copilot", "kiro-cli",
];

/// Pure: should a *resolved* binary be ignored because it is a Darwin host
/// binary that cannot `exec()` in this Linux container?
///
/// This must be consulted on EVERY resolution path, including the primary
/// `which::which` lookup — the container `PATH` includes the host-mounted
/// `~/.local/bin` (`/host-bin/local`), so on a macOS host `which` happily
/// returns the Darwin `claude` and, without this guard, version detection
/// execs it and surfaces an "Exec format error" instead of falling back to the
/// npx runtime / the Linux copy installed by `entrypoint.sh`.
pub(crate) fn should_skip_darwin_host_binary(
    name: &str,
    host_managed: bool,
    host_is_macos: bool,
    in_container: bool,
) -> bool {
    in_container && host_managed && host_is_macos && MACOS_HOST_BIN_SKIP.contains(&name)
}

/// Human-readable agent name (used in summaries, attribution lines, etc.).
pub fn agent_display_name(agent_type: &AgentType) -> String {
    match agent_type {
        AgentType::ClaudeCode => "Claude Code".into(),
        AgentType::Codex => "Codex".into(),
        AgentType::OpenCode => "OpenCode".into(),
        AgentType::Vibe => "Vibe".into(),
        AgentType::GeminiCli => "Gemini CLI".into(),
        AgentType::Kiro => "Kiro".into(),
        AgentType::CopilotCli => "GitHub Copilot".into(),
        AgentType::Ollama => "Ollama".into(),
        AgentType::LiteLlm => "LiteLLM".into(),
        AgentType::Nvidia => "NVIDIA".into(),
        AgentType::Custom => "Custom".into(),
    }
}

pub const AGENT_ALIASES: [(&str, AgentType); 10] = [
    ("@claude", AgentType::ClaudeCode),
    ("@codex", AgentType::Codex),
    ("@opencode", AgentType::OpenCode),
    ("@vibe", AgentType::Vibe),
    ("@gemini", AgentType::GeminiCli),
    ("@kiro", AgentType::Kiro),
    ("@copilot", AgentType::CopilotCli),
    ("@ollama", AgentType::Ollama),
    ("@litellm", AgentType::LiteLlm),
    ("@nvidia", AgentType::Nvidia),
];

/// Canonical agent aliases found in generated prose. This is useful for
/// display/introspection only: automatic delegation requires the explicit
/// marker parsed by `extract_agent_handoff_markers`. Mentions in Markdown
/// code are ignored and word boundaries reject email-like text.
pub fn agent_mentions_in_prose(content: &str) -> Vec<AgentType> {
    let prose = crate::core::anti_halluc::strip_inline_code(
        &crate::core::anti_halluc::strip_fenced_code(content),
    );
    let lower = prose.to_lowercase();
    let mut found = Vec::new();
    for (alias, agent) in AGENT_ALIASES {
        for (index, _) in lower.match_indices(alias) {
            let before = lower[..index].chars().next_back();
            let after = lower[index + alias.len()..].chars().next();
            let valid_before = before.is_none_or(|ch| ch.is_whitespace() || "([{\"'".contains(ch));
            let valid_after =
                after.is_none_or(|ch| ch.is_whitespace() || ")]}>,.!?;:\"'".contains(ch));
            if valid_before && valid_after {
                found.push((index, agent.clone()));
            }
        }
    }
    found.sort_by_key(|(index, _)| *index);
    let mut agents = Vec::new();
    for (_, agent) in found {
        if !agents.contains(&agent) {
            agents.push(agent);
        }
    }
    agents
}

/// Public accessor so `/api/health` can stamp the host label into its body
/// (used by the "Report bug" flow to pre-fill a GitHub issue template).
/// Keeping the core helper private preserves the module boundary.
pub fn detect_host_label_public() -> String {
    detect_host_label()
}

/// Detect the host platform label (WSL, macOS, Linux, Windows, etc.)
/// In Docker: uses runtime heuristics (env vars, /proc/version).
/// Native: uses compile-time detection + env var override.
fn detect_host_label() -> String {
    // 1. Trust the environment variable first (set by Makefile → .env → docker-compose)
    if let Ok(host_os) = crate::core::child_env::var("KRONN_HOST_OS") {
        if !host_os.is_empty() && host_os != "host" {
            return host_os;
        }
    }
    // 2. Heuristics (Linux/WSL/Docker Desktop detection)
    #[cfg(target_os = "linux")]
    {
        // WSL2 always sets WSL_DISTRO_NAME — check it first (more reliable than /proc/version)
        if crate::core::child_env::var("WSL_DISTRO_NAME").is_ok() {
            return "WSL".into();
        }
        if let Ok(version) = std::fs::read_to_string("/proc/version") {
            let lower = version.to_lowercase();
            if lower.contains("microsoft") || lower.contains("wsl") {
                return "WSL".into();
            }
            if lower.contains("linuxkit") || lower.contains("docker desktop") {
                tracing::debug!("Detected Docker Desktop (linuxkit/docker desktop in /proc/version), assuming macOS host. Set KRONN_HOST_OS to override.");
                return "macOS".into();
            }
        }
    }
    // 3. Compile-time detection for native execution
    #[cfg(target_os = "macos")]
    return "macOS".into();
    #[cfg(target_os = "windows")]
    return "Windows".into();
    #[cfg(target_os = "linux")]
    return "Linux".into();

    #[allow(unreachable_code)]
    "Unknown".into()
}

pub fn host_is_macos() -> bool {
    if let Ok(os) = crate::core::child_env::var("KRONN_HOST_OS") {
        return os.eq_ignore_ascii_case("macos");
    }
    cfg!(target_os = "macos") || detect_host_label() == "macOS"
}

/// Detect all known agents on the system
pub async fn detect_all() -> Vec<AgentDetection> {
    crate::core::versions::refresh_if_stale();
    // One-shot env dump at the start of a detection sweep. Critical for
    // diagnosing "why can't macOS see my agents" — the 4 env vars below
    // fully determine the detection logic and a mismatch between
    // Makefile/.env/docker-compose/entrypoint is the usual culprit.
    tracing::info!(
        target: "kronn::agent_detect",
        host_os = %crate::core::child_env::var("KRONN_HOST_OS").unwrap_or_else(|_| "<unset>".into()),
        host_home = %crate::core::child_env::var("KRONN_HOST_HOME").unwrap_or_else(|_| "<unset>".into()),
        host_bin = %crate::core::child_env::var("KRONN_HOST_BIN").unwrap_or_else(|_| "<unset>".into()),
        host_label = %detect_host_label(),
        "starting agent detection sweep",
    );

    // Probe every agent CONCURRENTLY. Each `detect_agent` spawns a `<binary>
    // --version` subprocess (and possibly an npx fallback), so running them
    // sequentially made the sweep ~N×(spawn latency) — ~13s on a 7-agent
    // host-managed WSL setup. join_all fires them at once → ~the slowest single
    // probe. Order is preserved (join_all keeps input order).
    let agents: Vec<AgentDetection> =
        futures::future::join_all(KNOWN_AGENTS.iter().map(detect_agent)).await;

    // Summary — lets the user grep `kronn::agent_detect` and see in one
    // place which agents the container found and which are missing.
    let summary: Vec<String> = agents
        .iter()
        .map(|a| {
            format!(
                "{:?}={}{}",
                a.agent_type,
                if a.installed {
                    "installed"
                } else if a.runtime_available {
                    "runtime"
                } else {
                    "missing"
                },
                a.path
                    .as_ref()
                    .map(|p| format!(" ({})", p))
                    .unwrap_or_default(),
            )
        })
        .collect();
    tracing::info!(target: "kronn::agent_detect", "sweep done: {}", summary.join(", "));

    agents
}

/// TTL for the whole-sweep cache below.
const DETECT_ALL_TTL: std::time::Duration = std::time::Duration::from_secs(60);
/// Soft wall on a single sweep when a STALE result already exists: under heavy
/// concurrent-agent load `get_version_from`'s `<binary> --version` spawns can
/// stall, and `setup/status` (which the boot blocks on) shouldn't hang — so on
/// overrun we keep serving the previous (still-valid) sweep. Generous, because
/// a legitimate sweep on a multi-agent host runs ~4-5s and we'd rather let it
/// COMPLETE (and refresh the cache) than churn. NEVER applied to a cold cache:
/// returning an empty agent list breaks discussion creation + the Agents page,
/// so a first/cold sweep always runs to completion (see detect_all_cached).
const DETECT_ALL_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);
/// Cache payload plus the single-flight state of an agent sweep.
#[derive(Default)]
struct DetectAllCache {
    value: Option<(Vec<AgentDetection>, Instant)>,
    refreshing: bool,
    generation: u64,
}
static DETECT_ALL_CACHE: std::sync::LazyLock<Mutex<DetectAllCache>> =
    std::sync::LazyLock::new(|| Mutex::new(DetectAllCache::default()));
static DETECT_ALL_REFRESHED: std::sync::LazyLock<tokio::sync::watch::Sender<u64>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(0).0);

/// Whether the last detection sweep found this agent installed. `true` while
/// no sweep has completed, so a cold start never drops a CLI's files (KT-971).
pub fn installed_or_unknown(agent: &AgentType) -> bool {
    #[cfg(any(test, feature = "test-support"))]
    if COLD_DETECTION_HOLDS.load(std::sync::atomic::Ordering::SeqCst) > 0 {
        return true;
    }
    let cache = DETECT_ALL_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    match cache.value.as_ref() {
        Some((detections, _)) => detections
            .iter()
            .any(|detection| &detection.agent_type == agent && detection.installed),
        None => true,
    }
}

/// The version the last detection sweep read for this agent. Never probes, so
/// error messages can name it on a hot path.
pub fn cached_version(agent: &AgentType) -> Option<String> {
    let cache = DETECT_ALL_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.value.as_ref().and_then(|(detections, _)| {
        detections
            .iter()
            .find(|detection| &detection.agent_type == agent)
            .and_then(|detection| detection.version.clone())
    })
}

#[cfg(any(test, feature = "test-support"))]
static COLD_DETECTION_HOLDS: std::sync::atomic::AtomicUsize =
    std::sync::atomic::AtomicUsize::new(0);

/// While held, [`installed_or_unknown`] answers as if no detection sweep had
/// completed, whatever sweep another test completes meanwhile.
#[cfg(any(test, feature = "test-support"))]
pub struct ColdDetection(());

#[cfg(any(test, feature = "test-support"))]
impl Drop for ColdDetection {
    fn drop(&mut self) {
        COLD_DETECTION_HOLDS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

#[cfg(any(test, feature = "test-support"))]
pub fn hold_cold_detection() -> ColdDetection {
    COLD_DETECTION_HOLDS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    ColdDetection(())
}

/// Run `f` as if no detection sweep had completed yet: for tests that need
/// every CLI's files regardless of what ran before or beside them.
#[cfg(any(test, feature = "test-support"))]
pub fn with_cold_detection_cache<T>(f: impl FnOnce() -> T) -> T {
    let _cold = hold_cold_detection();
    f()
}

/// Cached agent-detection sweep. `detect_all` spawns `<binary> --version` for
/// every installed agent on every call (~5s idle; under concurrent-agent load
/// the subprocess spawns contend and the call can hang for tens of seconds).
/// `setup/status` runs on every dashboard boot AND the frontend boot blocks on
/// it, so an uncached sweep froze the whole app on "Almost ready…" whenever a
/// batch/WF was spawning agents. Once a result exists it is always returned
/// immediately; an expired entry starts one background refresh.
/// `force = true` skips the cached list once: the caller waits for the sweep
/// running now or starts one (right after an install/uninstall). If that
/// sweep stores nothing while an older list exists, it gets the older list
/// and leaves a refresh running.
/// The list returned is always the result of a sweep that ended: a caller
/// whose sweep was invalidated or died waits for the next one, or starts it
/// after a growing pause (100 ms doubling to 5 s).
pub async fn detect_all_cached(force: bool) -> Vec<AgentDetection> {
    if force {
        if let Ok(mut cache) = RUNTIME_CACHE.lock() {
            cache.clear();
        }
    }
    detect_all_cached_with(force, detect_all).await
}

async fn detect_all_cached_with<F>(force: bool, detect: impl Fn() -> F) -> Vec<AgentDetection>
where
    F: std::future::Future<Output = Vec<AgentDetection>> + Send + 'static,
{
    enum CacheAction {
        Return(Vec<AgentDetection>),
        Wait,
        Start {
            generation: u64,
            stale_len: Option<usize>,
            return_stale: Option<Vec<AgentDetection>>,
        },
    }

    let mut force_refresh = force;
    // Sweeps this caller saw end without a list for it.
    let mut empty_rounds = 0u32;

    loop {
        // Subscribe before inspecting `refreshing`, otherwise a very fast
        // sweep could finish between the inspection and the await.
        let mut refreshed = DETECT_ALL_REFRESHED.subscribe();
        let action = {
            let mut cache = DETECT_ALL_CACHE.lock().unwrap_or_else(|e| e.into_inner());
            if !force_refresh {
                match cache.value.as_ref() {
                    Some((cached, at)) if at.elapsed() < DETECT_ALL_TTL => {
                        CacheAction::Return(cached.clone())
                    }
                    Some((cached, _)) if cache.refreshing => CacheAction::Return(cached.clone()),
                    Some((cached, _)) => {
                        let cached = cached.clone();
                        cache.refreshing = true;
                        CacheAction::Start {
                            generation: cache.generation,
                            stale_len: Some(cached.len()),
                            return_stale: Some(cached),
                        }
                    }
                    None if cache.refreshing => CacheAction::Wait,
                    None => {
                        cache.refreshing = true;
                        CacheAction::Start {
                            generation: cache.generation,
                            stale_len: None,
                            return_stale: None,
                        }
                    }
                }
            } else if cache.refreshing {
                CacheAction::Wait
            } else {
                cache.refreshing = true;
                CacheAction::Start {
                    generation: cache.generation,
                    stale_len: cache.value.as_ref().map(|(cached, _)| cached.len()),
                    return_stale: None,
                }
            }
        };

        match action {
            CacheAction::Return(cached) => return cached,
            CacheAction::Wait => {
                refreshed
                    .changed()
                    .await
                    .expect("refresh signal remains open");
                // An already-running sweep satisfies a forced refresh. If it
                // was invalidated while running, `value` is still empty and
                // the next loop starts a cold sweep for the new generation.
                force_refresh = false;
                empty_rounds = empty_rounds.saturating_add(1);
            }
            CacheAction::Start {
                generation,
                stale_len,
                return_stale,
            } => {
                let done = RefreshDone;
                // A sweep that keeps dying, or a runtime that drops the task
                // at once, is started again further and further apart. `done`
                // is held meanwhile: a caller cancelled here frees the others.
                let pause = restart_backoff(empty_rounds);
                if !pause.is_zero() {
                    tokio::time::sleep(pause).await;
                }
                tokio::spawn(run_detect_all_refresh(
                    detect(),
                    generation,
                    stale_len,
                    done,
                ));
                if let Some(stale) = return_stale {
                    return stale;
                }
                // A sweep that was invalidated, or died, stored nothing: the
                // next loop waits on the sweep running now or starts one.
                refreshed
                    .changed()
                    .await
                    .expect("refresh signal remains open");
                force_refresh = false;
                empty_rounds = empty_rounds.saturating_add(1);
            }
        }
    }
}

/// How long a caller waits before it starts a sweep again, after `rounds`
/// sweeps that stored nothing.
fn restart_backoff(rounds: u32) -> std::time::Duration {
    const FIRST: std::time::Duration = std::time::Duration::from_millis(100);
    const LONGEST: std::time::Duration = std::time::Duration::from_secs(5);
    match rounds {
        0 => std::time::Duration::ZERO,
        rounds => FIRST
            .checked_mul(1u32.checked_shl(rounds - 1).unwrap_or(u32::MAX))
            .map_or(LONGEST, |wait| wait.min(LONGEST)),
    }
}

/// Ends a sweep on drop, so one cancelled with its runtime does not leave
/// `refreshing` set and every later caller waiting.
struct RefreshDone;

impl Drop for RefreshDone {
    fn drop(&mut self) {
        DETECT_ALL_CACHE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .refreshing = false;
        DETECT_ALL_REFRESHED.send_modify(|completed| *completed = completed.wrapping_add(1));
    }
}

async fn run_detect_all_refresh<F>(
    detection: F,
    generation: u64,
    stale_len: Option<usize>,
    _done: RefreshDone,
) where
    F: std::future::Future<Output = Vec<AgentDetection>> + Send + 'static,
{
    // A cold cache must produce a real list. Once stale data exists, keep the
    // existing 30-second wall so a stuck executable cannot churn forever.
    let fresh = if stale_len.is_some() {
        match tokio::time::timeout(DETECT_ALL_BUDGET, detection).await {
            Ok(fresh) => Some(fresh),
            Err(_) => {
                tracing::warn!(
                    target: "kronn::agent_detect",
                    "detect_all exceeded {}s — keeping the previous sweep ({} agents)",
                    DETECT_ALL_BUDGET.as_secs(), stale_len.unwrap_or_default(),
                );
                None
            }
        }
    } else {
        Some(detection.await)
    };

    let mut cache = DETECT_ALL_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if cache.generation == generation {
        if let Some(fresh) = fresh {
            cache.value = Some((fresh, Instant::now()));
        }
    }
    drop(cache);
}

/// Drop the cached sweep so the next `detect_all_cached(false)` re-probes.
/// Called after install/uninstall so the UI reflects the change immediately.
pub fn invalidate_detect_cache() {
    let mut cache = DETECT_ALL_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.value = None;
    cache.generation = cache.generation.wrapping_add(1);
    drop(cache);
    if let Ok(mut cache) = RUNTIME_CACHE.lock() {
        cache.clear();
    }
}

/// A provider reached over HTTP with a credential, with no local binary and
/// nothing to install (KT-337). An empty `binary` is the marker: `find_binary("")`
/// can only ever fail, so such an agent must never go through local detection —
/// it would be reported as "missing" forever.
fn is_remote_provider(def: &AgentDef<'_>) -> bool {
    def.binary.is_empty()
}

/// Detect a single agent by checking if its binary exists in PATH or host bin dirs.
/// If no local binary is found but the agent has an npx package, probe runtime availability.
async fn detect_agent(def: &AgentDef<'_>) -> AgentDetection {
    let release = crate::core::versions::agent_status(&def.agent_type);
    // A remote provider has nothing to detect locally. `installed: true` is the
    // honest answer: the code is not what can be missing — the API key is, and
    // that is surfaced by its own settings card, not by binary detection.
    if is_remote_provider(def) {
        return AgentDetection {
            name: def.name.to_string(),
            agent_type: def.agent_type.clone(),
            installed: true,
            enabled: true,
            path: None,
            fallback_command: None,
            version: None,
            latest_version: release.latest.clone(),
            version_checked_at: release.checked_at.clone(),
            version_check_error: release.error.clone(),
            version_source_url: release.source_url.clone(),
            origin: def.origin.to_string(),
            install_command: None,
            host_managed: false,
            host_label: None,
            runtime_available: true,
            native_enabled: None,
            auth_ready: None,
            auth_setup_command: None,
            auth_reason: None,
            rtk_available: false,
            rtk_hook_configured: false,
            runtime_warning: None,
            shadowed_installs: None,
        };
    }
    // Check standard PATH first, then host-mounted bin directories
    let found = find_binary(def.binary);

    // RTK detection is agent-type-scoped: the binary check is global but the
    // hook check reads the specific agent's config file. Agents with no
    // shell-exec (Vibe) or no hookable config (Ollama) will return false.
    let rtk_available = crate::core::rtk_detect::rtk_binary_available();
    let rtk_hook_configured = crate::core::rtk_detect::rtk_hook_configured_for(&def.agent_type);

    let runtime_warning = detect_runtime_warning(&def.agent_type);

    if let Some(loc) = found {
        // Version detection may fail (broken symlinks) OR hang — some agent
        // CLIs do a network/update check on `--version` and can stall for
        // 10s+, which gated the whole sweep. Cap it: the agent is already
        // confirmed INSTALLED (find_binary hit); a slow/failed `--version`
        // just means no version string, never a missing agent.
        let bound = std::time::Duration::from_secs(3);
        let (version, auth_ready) = tokio::join!(
            tokio::time::timeout(bound, get_version_from(&loc.path)),
            async {
                // A native macOS install may also be found via KRONN_HOST_BIN.
                // The probe itself only runs on macOS.
                if def.agent_type == AgentType::GeminiCli {
                    return login::gemini_stored_key().await;
                }
                if def.agent_type != AgentType::Kiro || loc.via_wsl {
                    return None;
                }
                match login::login_status(&def.agent_type, Some(&loc.path), bound).await {
                    login::Login::SignedIn => Some(true),
                    login::Login::SignedOut => Some(false),
                    login::Login::Unknown => None,
                }
            }
        );
        let version = version.ok().and_then(Result::ok);
        // Host-mounted and WSL copies live outside this PATH: nothing to compare.
        let shadowed_installs = match version.as_deref() {
            Some(resolved_version) if !loc.host_managed && !loc.via_wsl => {
                shadowed_installs_in(
                    def.binary,
                    &loc.path,
                    resolved_version,
                    crate::core::child_env::var_os("PATH"),
                    SHADOW_PROBE_TIMEOUT,
                )
                .await
            }
            _ => Vec::new(),
        };
        let shadowed_installs = (!shadowed_installs.is_empty()).then_some(shadowed_installs);
        let host_label = if loc.via_wsl {
            Some("WSL".to_string())
        } else if loc.host_managed {
            Some(detect_host_label())
        } else {
            None
        };
        AgentDetection {
            name: def.name.to_string(),
            agent_type: def.agent_type.clone(),
            installed: true,
            enabled: true,
            path: Some(loc.path),
            fallback_command: None,
            version,
            latest_version: release.latest.clone(),
            version_checked_at: release.checked_at.clone(),
            version_check_error: release.error.clone(),
            version_source_url: release.source_url.clone(),
            origin: def.origin.to_string(),
            install_command: Some(def.install_cmd.to_string()),
            host_managed: loc.host_managed,
            host_label,
            runtime_available: true,
            native_enabled: None,
            auth_ready,
            auth_setup_command: None,
            auth_reason: None,
            rtk_available,
            rtk_hook_configured,
            runtime_warning,
            shadowed_installs,
        }
    } else {
        // No local binary — probe npx/uvx fallback
        let runtime = probe_runtime(def).await;
        AgentDetection {
            name: def.name.to_string(),
            agent_type: def.agent_type.clone(),
            installed: false,
            enabled: true,
            path: None,
            fallback_command: (!runtime.command.is_empty()).then_some(runtime.command),
            version: runtime.version,
            latest_version: release.latest,
            version_checked_at: release.checked_at,
            version_check_error: release.error,
            version_source_url: release.source_url,
            origin: def.origin.to_string(),
            install_command: Some(def.install_cmd.to_string()),
            host_managed: false,
            host_label: None,
            runtime_available: runtime.available,
            native_enabled: None,
            auth_ready: None,
            auth_setup_command: None,
            auth_reason: None,
            rtk_available,
            rtk_hook_configured,
            runtime_warning,
            shadowed_installs: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentAuthStatus {
    /// `Some(true)` — Kronn found a positive, confirmed auth signal.
    /// `Some(false)` — Kronn confirmed the runner cannot authenticate; this is
    /// the only value that should ever gate dispatch.
    /// `None` — Kronn has no reliable signal either way (e.g. the runner
    /// accepts environment credentials, its own provider config, or a local
    /// / no-auth provider Kronn cannot enumerate from here). Treat as
    /// runnable, same as `Some(true)`; `setup_command` remains a hint, not a
    /// warning.
    pub ready: Option<bool>,
    pub setup_command: Option<&'static str>,
    /// Stable code saying why `ready` is `Some(false)`, when Kronn knows it
    /// (e.g. [`AUTH_REASON_API_KEY_MISSING`]). Never carries a secret.
    pub reason: Option<&'static str>,
}

/// The provider refuses an anonymous call and no key resolves for it.
pub const AUTH_REASON_API_KEY_MISSING: &str = "api_key_missing";

/// Readiness of an HTTP provider that Kronn calls itself (KT-2031).
///
/// The key is resolved from the same `TokensConfig` slot the runner reads
/// ([`crate::db::external_api_connections::legacy_credential_for_agent`]),
/// which is also the credential slug of the provider's canonical connection.
/// Only the presence of a non-blank active key is checked, never its value.
///
/// Rule per preset: a preset that `requires_credential` (hosted NVIDIA) is not
/// ready without a key; a preset that may run keyless (a LiteLLM proxy without
/// a master key) stays ready, and its runs surface the proxy's own 401 if it
/// does demand one. `None` for an agent that is not such a provider.
fn http_provider_auth_status(
    agent_type: &AgentType,
    config: &AppConfig,
) -> Option<AgentAuthStatus> {
    let ready = !http_provider_key_missing(agent_type, &config.tokens)?;
    Some(AgentAuthStatus {
        ready: Some(ready),
        setup_command: None,
        reason: (!ready).then_some(AUTH_REASON_API_KEY_MISSING),
    })
}

/// Whether a native HTTP provider (`LiteLlm`, `Nvidia`) run without a named
/// connection lacks the key its preset requires: the rule behind its auth
/// readiness, shared with the workflow run preflight (KT-2045). `None` for an
/// agent that is not such a provider.
pub fn http_provider_key_missing(agent_type: &AgentType, tokens: &TokensConfig) -> Option<bool> {
    let (slug, preset) =
        crate::db::external_api_connections::legacy_credential_for_agent(agent_type)?;
    let key_resolves = tokens
        .active_key_for(slug)
        .is_some_and(|key| !key.trim().is_empty());
    Some(!key_resolves && preset.requires_credential())
}

#[derive(Debug, Default)]
struct GeminiAuthSignals {
    gemini_api_key: bool,
    google_api_key: bool,
    vertex_enabled: bool,
    google_cloud_project: bool,
    google_cloud_location: bool,
    application_default_credentials: bool,
    google_login_enabled: bool,
    compute_adc: bool,
}

// Through `child_env`: on the desktop, credentials are withheld from the
// process environment but still count.
fn env_present(name: &str) -> bool {
    crate::core::child_env::parent_var(name).is_some_and(|value| !value.is_empty())
}

fn env_is_true(name: &str) -> bool {
    crate::core::child_env::parent_var(name).is_some_and(|value| value == "true")
}

fn application_default_credentials_exist(
    explicit_path: Option<std::ffi::OsString>,
    home: Option<std::path::PathBuf>,
) -> bool {
    match explicit_path {
        Some(path) => !path.is_empty() && std::path::PathBuf::from(path).is_file(),
        None => home.is_some_and(|home| {
            home.join(".config/gcloud/application_default_credentials.json")
                .is_file()
        }),
    }
}

fn gemini_auth_signals(config: &AppConfig) -> GeminiAuthSignals {
    let kronn_key_enabled = !config
        .tokens
        .disabled_overrides
        .iter()
        .any(|provider| provider == "google")
        && config.tokens.has_active_key_for("google");
    let home = crate::core::child_env::var_os("KRONN_HOST_HOME")
        .or_else(|| crate::core::child_env::var_os("HOME"))
        .or_else(|| crate::core::child_env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let application_default_credentials = application_default_credentials_exist(
        crate::core::child_env::parent_var("GOOGLE_APPLICATION_CREDENTIALS"),
        home,
    );
    GeminiAuthSignals {
        gemini_api_key: kronn_key_enabled || env_present("GEMINI_API_KEY"),
        google_api_key: env_present("GOOGLE_API_KEY"),
        vertex_enabled: env_is_true("GOOGLE_GENAI_USE_VERTEXAI"),
        google_cloud_project: env_present("GOOGLE_CLOUD_PROJECT"),
        google_cloud_location: env_present("GOOGLE_CLOUD_LOCATION"),
        application_default_credentials,
        google_login_enabled: env_is_true("GOOGLE_GENAI_USE_GCA"),
        compute_adc: env_is_true("GEMINI_CLI_USE_COMPUTE_ADC") || env_is_true("CLOUD_SHELL"),
    }
}

fn string_map(value: &serde_json::Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.values().all(serde_json::Value::is_string))
}

fn string_array(value: &serde_json::Value) -> bool {
    value
        .as_array()
        .is_some_and(|items| items.iter().all(serde_json::Value::is_string))
}

fn primitive_map(value: &serde_json::Value) -> bool {
    value.as_object().is_some_and(|map| {
        map.values()
            .all(|value| value.is_string() || value.is_number() || value.is_boolean())
    })
}

fn gemini_mcp_entry_valid(value: &serde_json::Value) -> bool {
    let Some(entry) = value.as_object() else {
        return false;
    };
    entry.iter().all(|(key, value)| match key.as_str() {
        "command"
        | "cwd"
        | "url"
        | "httpUrl"
        | "tcp"
        | "targetAudience"
        | "targetServiceAccount"
        | "description" => value.is_string(),
        "type" => matches!(value.as_str(), Some("stdio" | "sse" | "http")),
        "authProviderType" => matches!(
            value.as_str(),
            Some("dynamic_discovery" | "google_credentials" | "service_account_impersonation")
        ),
        "args" | "includeTools" | "excludeTools" => string_array(value),
        "env" | "headers" => string_map(value),
        "extension" => primitive_map(value),
        "timeout" => value.is_number(),
        "trust" => value.is_boolean(),
        "oauth" => value.is_object(),
        _ => false,
    })
}

fn gemini_config_and_auth_ready(
    settings_path: &std::path::Path,
    oauth_credentials_exist: bool,
    signals: &GeminiAuthSignals,
) -> Option<bool> {
    let settings = match std::fs::read_to_string(settings_path) {
        Ok(raw) => match serde_json::from_str::<serde_json::Value>(&raw) {
            Ok(value) => value,
            Err(_) => return Some(false),
        },
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => serde_json::json!({}),
        Err(_) => return Some(false),
    };

    if let Some(servers) = settings.get("mcpServers") {
        let Some(servers) = servers.as_object() else {
            return Some(false);
        };
        if !servers.values().all(gemini_mcp_entry_valid) {
            return Some(false);
        }
    }

    let selected = settings
        .pointer("/security/auth/selectedType")
        .and_then(|value| value.as_str());
    Some(match selected {
        Some("oauth-personal") => oauth_credentials_exist,
        // An API key can be in the CLI's own store. Absent evidence
        // from the cached metadata probe, let the CLI decide at launch.
        Some("gemini-api-key") => return signals.gemini_api_key.then_some(true),
        Some("vertex-ai") | Some("USE_VERTEX_AI") => {
            signals.google_cloud_project
                && signals.google_cloud_location
                && (signals.google_api_key || signals.application_default_credentials)
        }
        Some("compute-default-credentials") | Some("COMPUTE_ADC") => signals.compute_adc,
        Some(_) => false,
        None => {
            signals.gemini_api_key
                || (signals.vertex_enabled
                    && signals.google_cloud_project
                    && signals.google_cloud_location
                    && (signals.google_api_key || signals.application_default_credentials))
                || (signals.google_login_enabled && oauth_credentials_exist)
                || signals.compute_adc
        }
    })
}

/// `opencode auth login` persists one JSON object keyed by provider id at
/// `~/.local/share/opencode/auth.json` (verified against `opencode auth
/// login --help`/`opencode auth list`, which reads the same file). A
/// non-empty object there means at least one provider is confirmed
/// configured; a missing file or an unparsable/empty object means this
/// particular file has nothing to offer — it says nothing about whether
/// *other* auth mechanisms are in play (see `opencode_auth_ready`).
fn opencode_auth_file_ready(path: &std::path::Path) -> bool {
    match std::fs::read_to_string(path) {
        Ok(raw) => serde_json::from_str::<serde_json::Value>(&raw)
            .ok()
            .and_then(|value| value.as_object().map(|map| !map.is_empty()))
            .unwrap_or(false),
        Err(_) => false,
    }
}

/// Whether OpenCode can authenticate a session.
///
/// `~/.local/share/opencode/auth.json` having a configured provider is a
/// confirmed positive signal (`Some(true)`). But OpenCode also accepts
/// provider credentials Kronn has no visibility into from a filesystem
/// check: environment variables, a project or user `opencode.json(c)`, an
/// `.env` picked up by the CLI itself, or a local / no-auth provider
/// (Ollama, LM Studio, a self-hosted OpenAI-compatible endpoint) that needs
/// no credential at all. A missing, empty, or unparsable auth file is
/// therefore not proof of "not ready" — it only means this one file has no
/// answer. Claiming `Some(false)` here would silently disable a runtime
/// that may well work; report `None` ("unknown, assume runnable") instead
/// and let `opencode acp` surface its own auth error if it truly has none.
/// This mirrors Vibe, whose CLI-owned keyring Kronn also declines to
/// second-guess.
fn opencode_auth_ready() -> Option<bool> {
    let home = crate::core::child_env::var_os("KRONN_HOST_HOME")
        .or_else(|| crate::core::child_env::var_os("HOME"))
        .or_else(|| crate::core::child_env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from)?;
    opencode_auth_file_ready(&home.join(".local/share/opencode/auth.json")).then_some(true)
}

fn gemini_auth_ready(config: &AppConfig) -> Option<bool> {
    let home = crate::core::child_env::var_os("KRONN_HOST_HOME")
        .or_else(|| crate::core::child_env::var_os("HOME"))
        .or_else(|| crate::core::child_env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let home = home?;
    gemini_config_and_auth_ready(
        &home.join(".gemini/settings.json"),
        home.join(".gemini/oauth_creds.json").is_file(),
        &gemini_auth_signals(config),
    )
}

/// Report whether the selected runner can authenticate before Kronn queues it.
///
/// CLI agents own local login state that Kronn must not second-guess. Recent
/// Vibe versions store `MISTRAL_API_KEY` in the OS keyring and intentionally
/// remove the old plaintext `~/.vibe/.env`; checking only env/files therefore
/// rejects a working CLI. Let Vibe resolve its own keyring and surface a real
/// runtime auth error if that lookup fails.
pub fn agent_auth_status(agent_type: &AgentType, config: &AppConfig) -> AgentAuthStatus {
    if let Some(status) = http_provider_auth_status(agent_type, config) {
        return status;
    }
    match agent_type {
        AgentType::GeminiCli => AgentAuthStatus {
            ready: gemini_auth_ready(config),
            setup_command: Some("gemini"),
            reason: None,
        },
        AgentType::OpenCode => AgentAuthStatus {
            ready: opencode_auth_ready(),
            setup_command: Some("opencode auth login"),
            reason: None,
        },
        // Copilot owns its login. Without a login probe we cannot claim to know it.
        AgentType::CopilotCli => AgentAuthStatus {
            ready: None,
            setup_command: None,
            reason: None,
        },
        // Kiro reports its own login during the cached binary sweep.
        AgentType::Kiro => AgentAuthStatus {
            ready: None,
            setup_command: Some("kiro-cli login"),
            reason: None,
        },
        AgentType::Vibe => AgentAuthStatus {
            ready: Some(true),
            setup_command: Some("vibe --setup"),
            reason: None,
        },
        _ => AgentAuthStatus {
            ready: Some(true),
            setup_command: None,
            reason: None,
        },
    }
}

/// Apply persisted enablement and auth readiness to a cached binary sweep.
pub fn apply_configured_status(agents: &mut [AgentDetection], config: &AppConfig) {
    for agent in agents {
        agent.enabled = !config.disabled_agents.contains(&agent.agent_type);
        agent.native_enabled = config.agents.native_permission(&agent.agent_type);
        let auth = agent_auth_status(&agent.agent_type, config);
        // The cached sweep holds only a positive Keychain match for Gemini.
        // Never let it override a different login mode or invalid settings.
        agent.auth_ready = match agent.agent_type {
            AgentType::Kiro => agent.auth_ready,
            AgentType::GeminiCli => auth.ready.or(agent.auth_ready.filter(|ready| *ready)),
            _ => auth.ready,
        };
        agent.auth_setup_command = auth.setup_command.map(str::to_string);
        agent.auth_reason = auth.reason.map(str::to_string);
        // The `litellm` binary only serves a proxy of this machine: one
        // declared elsewhere runs without it (KT-2478).
        if agent.agent_type == AgentType::LiteLlm && lite_llm_declared(config) {
            agent.runtime_available = true;
        }
    }
}

/// Whether a LiteLLM proxy was named, in Settings or by `LITELLM_BASE_URL`: the
/// default address says nothing about one being there.
fn lite_llm_declared(config: &AppConfig) -> bool {
    let named = |url: &str| !url.trim().is_empty();
    config
        .agents
        .lite_llm
        .base_url
        .as_deref()
        .is_some_and(named)
        || crate::core::child_env::var("LITELLM_BASE_URL")
            // `resolve_base_url` skips an address that only a server listens on.
            .is_ok_and(|url| {
                named(&url) && !crate::core::ollama_endpoint::is_exposed_host(url.trim())
            })
}

/// The cached sweep as this Kronn is configured.
pub async fn detect_configured(config: &tokio::sync::RwLock<AppConfig>) -> Vec<AgentDetection> {
    let mut agents = detect_all_cached(false).await;
    apply_configured_status(&mut agents, &*config.read().await);
    agents
}

/// How long a stale copy may take to print its version before it is skipped:
/// detection must not wait on a broken install.
const SHADOW_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// Other copies of `binary` on `search_path` that the resolved one shadows, kept
/// only when their version differs from `resolved_version`. A copy that does
/// not answer within `probe_timeout` is skipped.
async fn shadowed_installs_in(
    binary: &str,
    resolved: &str,
    resolved_version: &str,
    search_path: Option<std::ffi::OsString>,
    probe_timeout: std::time::Duration,
) -> Vec<ShadowedInstall> {
    let Some(search_path) = search_path else {
        return Vec::new();
    };
    let Ok(cwd) = std::env::current_dir() else {
        return Vec::new();
    };
    let Ok(candidates) = which::which_in_all(binary, Some(search_path), cwd) else {
        return Vec::new();
    };
    let real = |path: &std::path::Path| std::fs::canonicalize(path).unwrap_or(path.to_path_buf());
    let mut seen = std::collections::HashSet::from([real(std::path::Path::new(resolved))]);
    let mut shadowed = Vec::new();
    for candidate in candidates.take(8) {
        if !seen.insert(real(&candidate)) {
            continue;
        }
        let path = candidate.to_string_lossy().to_string();
        let probe = tokio::time::timeout(probe_timeout, get_version_from(&path)).await;
        if let Ok(Ok(version)) = probe {
            if version != resolved_version {
                shadowed.push(ShadowedInstall { path, version });
            }
        }
    }
    shadowed
}

/// Surface a per-agent runtime-degradation warning to the frontend.
///
/// Both cases today are Vibe, and both are silent by nature — the agent
/// starts fine and simply has fewer capabilities than the config implies:
///
///   - `vibe.sdk_fallback` — `vibe-runner.py` hit the SDK signature
///     mismatch this boot cycle and wrote a sentinel (cf.
///     `_sdk_sentinel_path`). Later calls skip the SDK probe and use the
///     direct Mistral API: faster, but with no local tools.
///   - `vibe.project_config_untrusted` — Vibe's trust store rejects a
///     `.vibe` directory Kronn manages, so it loads none of the MCP
///     servers listed in the file it can plainly see.
///
/// Returns the i18n key the frontend will resolve, or `None` when the
/// agent is running in its primary mode.
fn detect_runtime_warning(agent_type: &AgentType) -> Option<String> {
    if !matches!(agent_type, AgentType::Vibe) {
        return None;
    }
    // Mirror of vibe-runner.py:_sdk_sentinel_path. Per-uid suffix +
    // XDG_RUNTIME_DIR / TMPDIR / /tmp fallback. Auto-clears on
    // machine reboot, so this warning is self-healing.
    let base = crate::core::child_env::var("XDG_RUNTIME_DIR")
        .or_else(|_| crate::core::child_env::var("TMPDIR"))
        .unwrap_or_else(|_| "/tmp".into());
    let uid_suffix = if cfg!(unix) {
        // Pull libc::getuid via a tiny detour: read /proc/self/status. Avoids
        // pulling a libc dep just for this.
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("Uid:"))
                    .and_then(|l| l.split_whitespace().nth(1))
                    .map(|n| n.to_string())
            })
            .unwrap_or_else(|| "unknown".to_string())
    } else {
        "win".to_string()
    };
    let sentinel = std::path::Path::new(&base).join(format!("kronn-vibe-no-sdk-{}", uid_suffix));
    if sentinel.exists() {
        return Some("vibe.sdk_fallback".to_string());
    }
    // A revoked workspace trust makes Vibe ignore the config Kronn writes, so
    // the agent starts with none of its MCP servers and nothing says why.
    // Read from the trust store itself — no project list needed.
    if crate::core::vibe_trust::TrustStore::load()
        .is_some_and(|store| !store.blocked_kronn_configs().is_empty())
    {
        return Some("vibe.project_config_untrusted".to_string());
    }
    None
}

/// KT-2336 — Ollama is a server: with no binary here it may still run on
/// another machine, in a container or as an app whose CLI is not on PATH.
/// The endpoint the runner uses answering is what makes it runnable.
async fn probe_ollama_server(base: &str) -> RuntimeProbe {
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_millis(1500))
        .build()
    else {
        return RuntimeProbe::default();
    };
    let Ok(response) = client
        .get(format!("{}/api/version", base.trim_end_matches('/')))
        .send()
        .await
    else {
        return RuntimeProbe::default();
    };
    if !response.status().is_success() {
        return RuntimeProbe::default();
    }
    // Ollama names its version: any other 200 on that port is not Ollama.
    let Some(version) = response
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|body| body["version"].as_str().map(str::to_owned))
        .filter(|version| !version.trim().is_empty())
    else {
        return RuntimeProbe::default();
    };
    RuntimeProbe {
        available: true,
        command: Vec::new(),
        version: Some(version),
    }
}

/// Probe whether an agent is runnable via npx/uvx, with caching.
/// Uses the same fallback path as the runner: `npx --yes <pkg> --version`.
async fn probe_runtime(def: &AgentDef<'_>) -> RuntimeProbe {
    if def.agent_type == AgentType::Ollama {
        // A test sees an Ollama only at an endpoint it set, never the
        // machine's own (KT-1189).
        if crate::core::cmd::real_agents_forbidden()
            && crate::core::child_env::var("OLLAMA_HOST").is_err()
        {
            return RuntimeProbe::default();
        }
        return probe_ollama_server(&crate::core::ollama_endpoint::ollama_base_url()).await;
    }
    let npx_pkg = match def.agent_type {
        AgentType::ClaudeCode => Some("@anthropic-ai/claude-code"),
        AgentType::Codex => Some("@openai/codex"),
        AgentType::OpenCode => Some("opencode-ai"),
        AgentType::GeminiCli => Some("@google/gemini-cli"),
        AgentType::CopilotCli => Some("@github/copilot"),
        AgentType::Vibe => None, // uvx, handled differently
        // Remote HTTP endpoint: nothing to run locally (KT-337).
        AgentType::Nvidia => None,
        AgentType::Kiro => None,    // Native binary, no npx package
        AgentType::Ollama => None,  // A server: probed above
        AgentType::LiteLlm => None, // uv tool, not npx
        AgentType::Custom => None,
    };

    let Some(pkg) = npx_pkg else {
        return RuntimeProbe::default();
    };
    probe_npx_runtime(pkg, false, &std::env::temp_dir()).await
}

pub fn npx_invocation(package: &str, args: &[String]) -> (String, Vec<String>, bool) {
    let location = find_binary("npx");
    let via_wsl = location.as_ref().is_some_and(|loc| loc.via_wsl);
    let executable = location.map(|loc| loc.path).unwrap_or_else(|| "npx".into());
    let mut argv = vec!["--yes".into(), package.into()];
    argv.extend_from_slice(args);
    (executable, argv, via_wsl)
}

pub async fn probe_npx_runtime(
    package: &str,
    refresh: bool,
    work_dir: &std::path::Path,
) -> RuntimeProbe {
    probe_npx_invocation(npx_invocation(package, &[]), refresh, work_dir).await
}

async fn probe_npx_invocation(
    invocation: (String, Vec<String>, bool),
    refresh: bool,
    work_dir: &std::path::Path,
) -> RuntimeProbe {
    let (executable, args, via_wsl) = invocation;
    let family = crate::core::child_env::AgentFamily::from_launch(
        &executable,
        args.get(1).map(String::as_str),
        "",
    );
    // A test that forbids real agents: the `npx` of the machine would download
    // and start a real agent CLI. The injected answer is "no fallback runtime"
    // (KT-1189).
    if crate::core::cmd::real_agents_forbidden()
        && crate::core::cmd::real_agent_guard::real_agent_binary(
            std::ffi::OsStr::new(&executable),
            crate::core::child_env::ChildRoute::Agent(family),
            crate::core::child_env::var_os("PATH"),
        )
        .is_some()
    {
        return RuntimeProbe::default();
    }
    let (executable, args, work_dir) =
        wsl::platform_agent_invocation(executable, args, via_wsl, work_dir);
    let command: Vec<String> = std::iter::once(executable.clone())
        .chain(args.iter().cloned())
        .collect();
    let cache_key = (command.clone(), work_dir.clone());

    if !refresh {
        if let Ok(cache) = RUNTIME_CACHE.lock() {
            if let Some((probe, probed_at)) = cache.get(&cache_key) {
                if probed_at.elapsed().as_secs() < RUNTIME_CACHE_TTL_SECS {
                    return probe.clone();
                }
            }
        }
    }

    tracing::info!(?command, "Probing agent fallback runtime");
    // Same scrubbed discovery environment as every other version probe; only
    // the directory follows the run so the announced version is the one it gets.
    let mut cmd = crate::core::cmd::discovery_cmd(&executable, family);
    cmd.args(&args)
        .arg("--version")
        .current_dir(work_dir)
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let result = tokio::time::timeout(std::time::Duration::from_secs(15), cmd.output()).await;

    let (available, version) = match result {
        Ok(Ok(output)) => (output.status.success(), version_from_output(&output).ok()),
        _ => (false, None),
    };
    let probe = RuntimeProbe {
        available,
        command: command.clone(),
        version,
    };

    if let Ok(mut cache) = RUNTIME_CACHE.lock() {
        cache.insert(cache_key, (probe.clone(), Instant::now()));
    }

    tracing::info!(?probe, "Agent fallback runtime probe finished");
    probe
}

/// Result of finding a binary: path + whether it comes from the host
pub struct BinaryLocation {
    pub path: String,
    pub host_managed: bool,
    /// True if the binary was found inside WSL (Windows only)
    pub via_wsl: bool,
}

/// Find a binary in PATH or KRONN_HOST_BIN directories.
/// Symlinks from the host may be broken inside the container,
/// so we check for the entry's existence in the directory listing
/// rather than following the symlink.
pub fn find_binary(name: &str) -> Option<BinaryLocation> {
    let found = find_binary_on_machine(name);
    // A test that forbids real agents: an agent CLI installed on the
    // developer's machine is not one the test provided — it would make the
    // result depend on the machine and start the real CLI at the version probe
    // (KT-1189). Stubs the test wrote under the temporary directory are still
    // found.
    if !crate::core::cmd::real_agents_forbidden() {
        return found;
    }
    found.filter(|location| {
        !crate::core::cmd::real_agent_guard::is_machine_agent(name, &location.path)
    })
}

fn find_binary_on_machine(name: &str) -> Option<BinaryLocation> {
    // Collect host-bin directories once (used to check if a PATH-resolved binary
    // actually lives on a host mount and should be flagged as host_managed).
    let host_dirs: Vec<std::path::PathBuf> = crate::core::child_env::var("KRONN_HOST_BIN")
        .ok()
        .map(|v| std::env::split_paths(&v).collect())
        .unwrap_or_default();
    let in_container = crate::core::env::is_docker();
    let macos_host = host_is_macos();

    tracing::debug!(
        target: "kronn::agent_detect",
        "find_binary('{}'): PATH={:?}, host_dirs={:?}, in_container={}, host_is_macos={}",
        name,
        crate::core::child_env::var("PATH").ok(),
        host_dirs,
        in_container,
        macos_host,
    );

    if let Some(location) = find_binary_in_paths(
        name,
        crate::core::child_env::var_os("PATH"),
        std::env::current_dir().ok(),
        &host_dirs,
        macos_host,
        in_container,
    ) {
        return Some(location);
    }

    // On Linux native: probe non-PATH package manager locations.
    // `which::which` only checks $PATH, but Snap/Flatpak/Nix install binaries
    // outside the standard PATH on minimal Tauri-launched sessions. We probe
    // explicitly so users with `snap install …` or NixOS profiles get
    // proper detection without having to fix their shell rc files.
    #[cfg(target_os = "linux")]
    {
        let mut linux_dirs: Vec<std::path::PathBuf> = vec![
            std::path::PathBuf::from("/snap/bin"),
            std::path::PathBuf::from("/var/lib/flatpak/exports/bin"),
            std::path::PathBuf::from("/run/current-system/sw/bin"),
        ];
        if let Ok(home) = crate::core::child_env::var("HOME") {
            linux_dirs.push(std::path::PathBuf::from(format!(
                "{}/.local/share/flatpak/exports/bin",
                home
            )));
            linux_dirs.push(std::path::PathBuf::from(format!(
                "{}/.nix-profile/bin",
                home
            )));
            linux_dirs.push(std::path::PathBuf::from(format!("{}/.asdf/shims", home)));
            linux_dirs.push(std::path::PathBuf::from(format!("{}/.local/bin", home)));
        }
        for dir in &linux_dirs {
            let candidate = dir.join(name);
            let host_managed = host_dirs.iter().any(|dir| candidate.starts_with(dir));
            if candidate.exists()
                && !should_skip_darwin_host_binary(name, host_managed, macos_host, in_container)
            {
                return Some(BinaryLocation {
                    path: candidate.to_string_lossy().to_string(),
                    host_managed,
                    via_wsl: false,
                });
            }
        }
    }

    // On Windows native: try finding the binary inside WSL.
    // 1. Use bash -lc (login shell) to pick up the user's full PATH.
    // 2. Fallback: probe common install locations directly, because some distros
    //    guard PATH modifications behind an interactive-shell check in .bashrc,
    //    which means a login-only shell (-l without -i) may miss them.
    #[cfg(target_os = "windows")]
    {
        // SECURITY: `name` is interpolated into a shell command. Reject anything
        // that isn't a plain executable identifier so a future caller can never
        // turn this into a command-injection sink. Agent names are static
        // strings (claude, codex, gemini, …) so this is purely defensive.
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            tracing::warn!("Refusing WSL binary lookup for suspicious name: {:?}", name);
            return None;
        }

        // Login-shell lookup. We pass the binary name through `command -v` rather
        // than `which` so it works even when which is not installed inside the
        // WSL distro. Single-quoted to avoid shell interpolation surprises.
        let mut cmd = crate::core::cmd::sync_tool_cmd("wsl.exe");
        cmd.args(["-e", "bash", "-lc", &format!("command -v '{}'", name)]);
        if let Ok(output) = cmd.output() {
            if output.status.success() {
                let wsl_path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !wsl_path.is_empty() {
                    return Some(BinaryLocation {
                        path: wsl_path,
                        host_managed: true,
                        via_wsl: true,
                    });
                }
            }
        }

        // Fallback: probe well-known directories inside WSL.
        // Each path is double-quoted in the shell so spaces in $HOME (rare on
        // WSL but possible with custom usernames) cannot break the test out of
        // its argument; the binary name is constrained above to safe ASCII.
        let probe_paths = [
            format!("\"$HOME/.local/bin/{}\"", name),
            format!("\"$HOME/.kiro/bin/{}\"", name),
            format!("\"/usr/local/bin/{}\"", name),
            format!("\"$HOME/.npm-global/bin/{}\"", name),
        ];
        let test_script = probe_paths
            .iter()
            .map(|p| format!("test -x {} && echo {}", p, p))
            .collect::<Vec<_>>()
            .join(" || ");
        let mut cmd = crate::core::cmd::sync_tool_cmd("wsl.exe");
        cmd.args(["-e", "bash", "-c", &test_script]);
        if let Ok(output) = cmd.output() {
            if output.status.success() {
                let wsl_path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !wsl_path.is_empty() {
                    return Some(BinaryLocation {
                        path: wsl_path,
                        host_managed: true,
                        via_wsl: true,
                    });
                }
            }
        }
    }

    tracing::debug!(
        target: "kronn::agent_detect",
        "find_binary('{}'): NOT FOUND (not in PATH, not in host_dirs, not in platform-specific fallbacks)",
        name,
    );
    None
}

/// The agent family whose own settings a version probe of `binary_path` reads.
fn version_probe_family(binary_path: &str) -> crate::core::child_env::AgentFamily {
    crate::core::child_env::AgentFamily::from_launch(binary_path, None, "")
}

fn find_binary_in_paths(
    name: &str,
    paths: Option<std::ffi::OsString>,
    cwd: Option<std::path::PathBuf>,
    host_dirs: &[std::path::PathBuf],
    macos_host: bool,
    in_container: bool,
) -> Option<BinaryLocation> {
    // Standard PATH
    for path in cwd
        .and_then(|cwd| which::which_in_all(name, paths, cwd).ok())
        .into_iter()
        .flatten()
    {
        let resolved = path.to_string_lossy().to_string();
        // If the binary resolved by `which` lives under a KRONN_HOST_BIN directory,
        // it is host-managed (mounted from the host into the container).
        let host_managed = host_dirs.iter().any(|dir| path.starts_with(dir));
        // A Darwin host binary reachable via PATH (the container mounts the
        // host `~/.local/bin` onto PATH) must NOT be returned — it can't exec
        // here. Fall through to the host-dir scan / Linux-package probes /
        // npx runtime fallback instead of surfacing an "Exec format error".
        if should_skip_darwin_host_binary(name, host_managed, macos_host, in_container) {
            tracing::debug!(
                target: "kronn::agent_detect",
                "find_binary('{}'): skipping Darwin host-mounted binary resolved via PATH at {} (macOS host — using Linux copy / npx runtime instead)",
                name, resolved,
            );
        } else {
            tracing::debug!(
                target: "kronn::agent_detect",
                "find_binary('{}'): resolved via PATH -> {} (host_managed={})",
                name, resolved, host_managed,
            );
            return Some(BinaryLocation {
                path: resolved,
                host_managed,
                via_wsl: false,
            });
        }
    }

    // Host-mounted bin directories — fallback when `which` fails (e.g. broken symlinks)
    // On Windows, npm installs create .cmd/.exe wrappers (e.g. claude.cmd, codex.cmd).
    // Match both exact name and name with common Windows extensions.
    for dir in host_dirs {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let file_name = entry.file_name();
                let file_name_str = file_name.to_string_lossy();
                let matches = file_name_str == name
                    || file_name_str == format!("{}.cmd", name)
                    || file_name_str == format!("{}.exe", name)
                    || file_name_str == format!("{}.ps1", name);
                if matches {
                    // On macOS hosts, host-mounted binaries are Darwin
                    // binaries that cannot execute in this Linux container.
                    // The entrypoint.sh installs Linux versions via npm/curl.
                    // These entries live under a host-mount dir, so they are
                    // host_managed by construction. Source of truth for the
                    // skip list is MACOS_HOST_BIN_SKIP above — a test enforces
                    // that every npm agent is covered.
                    if should_skip_darwin_host_binary(name, true, macos_host, in_container) {
                        tracing::debug!(
                            target: "kronn::agent_detect",
                            "find_binary('{}'): skipping Darwin host-mounted binary at {} (macOS host — Linux copy should come from entrypoint.sh)",
                            name,
                            entry.path().display(),
                        );
                        continue;
                    }
                    return Some(BinaryLocation {
                        path: entry.path().to_string_lossy().to_string(),
                        host_managed: true,
                        via_wsl: false,
                    });
                }
            }
        }
    }

    None
}

/// Try to get the version of an agent from its full path.
/// On Windows, if the path is a WSL Linux path (starts with /), run via wsl.exe.
async fn get_version_from(binary_path: &str) -> Result<String> {
    let output = {
        #[cfg(target_os = "windows")]
        {
            if binary_path.starts_with('/') {
                // WSL path — run via wsl.exe with login shell for correct PATH
                crate::core::cmd::discovery_cmd("wsl.exe", version_probe_family(binary_path))
                    .args(["-e", "bash", "-lc", &format!("{} --version", binary_path)])
                    .output()
                    .await?
            } else {
                crate::core::cmd::discovery_cmd(binary_path, version_probe_family(binary_path))
                    .arg("--version")
                    .output()
                    .await?
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            crate::core::cmd::discovery_cmd(binary_path, version_probe_family(binary_path))
                .arg("--version")
                .output()
                .await?
        }
    };

    version_from_output(&output)
}

fn version_from_output(output: &std::process::Output) -> Result<String> {
    anyhow::ensure!(
        output.status.success(),
        "Version command failed: {}",
        output.status
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);

    // Some tools print version to stderr
    let version_str = if stdout.trim().is_empty() {
        stderr.trim().to_string()
    } else {
        stdout.trim().to_string()
    };

    // Extract semver pattern
    let raw = version_str.lines().next().unwrap_or(&version_str);
    anyhow::ensure!(!raw.is_empty(), "Version command returned no version");
    if let Some(m) = regex_lite::Regex::new(r"\d+\.\d+\.\d+")
        .ok()
        .and_then(|re| re.find(raw))
    {
        Ok(m.as_str().to_string())
    } else {
        Ok(raw.to_string())
    }
}

/// Check if a runtime prerequisite is available (e.g. npm, uv, curl)
pub fn check_prerequisite(cmd: &str) -> bool {
    which::which(cmd).is_ok()
}

/// A program an agent's install command needs on the PATH.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InstallPrerequisite {
    /// The command looked up on the PATH (`npm`, `uv`, `brew`).
    pub command: &'static str,
    /// The program to install, as its maker names it.
    pub program: &'static str,
    /// Where to get it.
    pub url: &'static str,
}

impl InstallPrerequisite {
    /// The English sentence agents and logs read.
    pub fn sentence(&self) -> String {
        format!("{} is required. Install it from {}", self.program, self.url)
    }
}

const NODE: InstallPrerequisite = InstallPrerequisite {
    command: "npm",
    program: "Node.js",
    url: "https://nodejs.org",
};
const UV: InstallPrerequisite = InstallPrerequisite {
    command: "uv",
    program: "uv",
    url: "https://docs.astral.sh/uv",
};
#[cfg(target_os = "macos")]
const HOMEBREW: InstallPrerequisite = InstallPrerequisite {
    command: "brew",
    program: "Homebrew",
    url: "https://brew.sh",
};

/// Prerequisite needed for each agent's install command
fn install_prerequisite(agent_type: &AgentType) -> Option<InstallPrerequisite> {
    match agent_type {
        AgentType::ClaudeCode
        | AgentType::Codex
        | AgentType::OpenCode
        | AgentType::GeminiCli
        | AgentType::CopilotCli => Some(NODE),
        AgentType::Vibe | AgentType::LiteLlm => Some(UV),
        // The macOS install command goes through Homebrew; the Linux script
        // and winget carry their own dependencies.
        #[cfg(target_os = "macos")]
        AgentType::Ollama => Some(HOMEBREW),
        #[cfg(not(target_os = "macos"))]
        AgentType::Ollama => None,
        // Nvidia is a remote endpoint: no local prerequisite to install.
        AgentType::Kiro | AgentType::Nvidia | AgentType::Custom => None,
    }
}

/// The prerequisite `agent_type`'s install lacks, judged by `available`: the
/// install routes refuse it before they ask for any confirmation (KT-2332).
pub fn missing_install_prerequisite(
    agent_type: &AgentType,
    available: impl Fn(&str) -> bool,
) -> Option<InstallPrerequisite> {
    install_prerequisite(agent_type).filter(|needed| !available(needed.command))
}

/// The command that installs `agent_type`; `None` when there is nothing to
/// install (NVIDIA is a remote endpoint, a custom agent is a connection).
pub fn install_command(agent_type: &AgentType) -> Option<&'static str> {
    KNOWN_AGENTS
        .iter()
        .find(|d| std::mem::discriminant(&d.agent_type) == std::mem::discriminant(agent_type))
        .map(|d| d.install_cmd)
        .filter(|cmd| !cmd.trim().is_empty())
}

/// [`missing_install_prerequisite`] on the PATH, off the async worker: the
/// lookup reads the file system.
pub(crate) async fn missing_install_prerequisite_on_path(
    agent_type: &AgentType,
) -> Result<Option<InstallPrerequisite>> {
    let agent_type = agent_type.clone();
    Ok(tokio::task::spawn_blocking(move || {
        missing_install_prerequisite(&agent_type, check_prerequisite)
    })
    .await?)
}

pub async fn install_agent(agent_type: &AgentType) -> Result<String> {
    let install_cmd = install_command(agent_type)
        .ok_or_else(|| anyhow::anyhow!("This agent has nothing to install"))?;

    // Check prerequisite before attempting install
    if let Some(missing) = missing_install_prerequisite_on_path(agent_type).await? {
        anyhow::bail!("{}", missing.sentence());
    }

    tracing::info!("Installing agent: {}", install_cmd);

    let output = run_shell_cmd(install_cmd).await?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        let err = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("Installation failed: {}", err)
    }
}

/// Uninstall an agent
pub async fn uninstall_agent(agent_type: &AgentType) -> Result<String> {
    let def = KNOWN_AGENTS
        .iter()
        .find(|d| std::mem::discriminant(&d.agent_type) == std::mem::discriminant(agent_type))
        .ok_or_else(|| anyhow::anyhow!("Unknown agent type"))?;

    let uninstall_cmd = match def.agent_type {
        AgentType::ClaudeCode => "npm uninstall -g @anthropic-ai/claude-code",
        AgentType::Codex => "npm uninstall -g @openai/codex",
        AgentType::OpenCode => "npm uninstall -g opencode-ai",
        #[cfg(unix)]
        AgentType::Vibe => "uv tool uninstall mistral-vibe 2>/dev/null || pipx uninstall mistral-vibe 2>/dev/null || pip3 uninstall -y mistral-vibe",
        #[cfg(windows)]
        AgentType::Vibe => "uv tool uninstall mistral-vibe",
        AgentType::GeminiCli => "npm uninstall -g @google/gemini-cli",
        AgentType::CopilotCli => "npm uninstall -g @github/copilot",
        #[cfg(unix)]
        AgentType::Kiro => "rm -f $(which kiro-cli)",
        #[cfg(windows)]
        AgentType::Kiro => "where kiro-cli >nul 2>&1 && del /f /q kiro-cli",
        #[cfg(unix)]
        AgentType::Ollama => "sudo rm -f $(which ollama)",
        #[cfg(windows)]
        AgentType::Ollama => "winget uninstall Ollama.Ollama",
        AgentType::LiteLlm => "uv tool uninstall litellm",
        // Nothing is installed locally for a remote endpoint (KT-337).
        AgentType::Nvidia => anyhow::bail!("NVIDIA is a remote endpoint: nothing to uninstall"),
        AgentType::Custom => anyhow::bail!("Cannot uninstall custom agents"),
    };

    tracing::info!("Uninstalling agent: {}", uninstall_cmd);

    let output = run_shell_cmd(uninstall_cmd).await?;

    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).to_string())
    } else {
        let err = String::from_utf8_lossy(&output.stderr);
        anyhow::bail!("Uninstall failed: {}", err)
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use serial_test::serial;

    /// KT-2336 — detection of an Ollama with no binary here: runnable through
    /// the endpoint `OLLAMA_HOST` names, with nothing to spawn. Without that
    /// variable a test never reaches the machine's own Ollama (KT-1189).
    #[tokio::test]
    #[serial]
    async fn detection_finds_an_ollama_served_elsewhere_and_never_the_machines_own_in_a_test() {
        struct RestoreHost(Option<String>);
        impl Drop for RestoreHost {
            fn drop(&mut self) {
                match &self.0 {
                    Some(value) => crate::core::child_env::set_var("OLLAMA_HOST", value),
                    None => crate::core::child_env::remove_var("OLLAMA_HOST"),
                }
            }
        }
        let _restore = RestoreHost(crate::core::child_env::var("OLLAMA_HOST").ok());
        let fixture = AgentDef {
            name: "Ollama fixture",
            agent_type: AgentType::Ollama,
            binary: "kronn-kt2336-missing-ollama",
            origin: "test",
            install_cmd: "",
        };
        assert!(crate::core::cmd::real_agents_forbidden());

        crate::core::child_env::remove_var("OLLAMA_HOST");
        let unset = detect_agent(&fixture).await;
        assert!(!unset.installed);
        assert!(
            !unset.runtime_available,
            "the machine's own Ollama is out of a test's reach"
        );

        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/api/version"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"version": "0.40.21"})),
            )
            .mount(&server)
            .await;
        crate::core::child_env::set_var("OLLAMA_HOST", server.uri());
        let served = detect_agent(&fixture).await;
        assert!(!served.installed, "installed still means a binary here");
        assert!(served.runtime_available);
        assert_eq!(served.fallback_command, None, "nothing to spawn");
        assert_eq!(served.version.as_deref(), Some("0.40.21"));
    }

    fn detection(agent: AgentType, installed: bool) -> AgentDetection {
        serde_json::from_value(serde_json::json!({
            "name": format!("{agent:?}"), "agent_type": agent, "installed": installed,
            "enabled": true, "path": null, "version": null, "latest_version": null,
            "origin": "test", "install_command": null, "host_managed": false,
            "host_label": null, "runtime_available": installed, "auth_ready": null,
            "auth_setup_command": null, "rtk_available": false,
            "rtk_hook_configured": false, "runtime_warning": null,
        }))
        .expect("a minimal detection")
    }

    /// KT-2478 — a LiteLLM proxy declared in Settings runs with no `litellm`
    /// here; none declared, or the agent switched off, leaves it as it was.
    #[test]
    #[serial]
    fn a_declared_lite_llm_proxy_runs_without_a_local_binary() {
        struct RestoreUrl(Option<String>);
        impl Drop for RestoreUrl {
            fn drop(&mut self) {
                match &self.0 {
                    Some(value) => crate::core::child_env::set_var("LITELLM_BASE_URL", value),
                    None => crate::core::child_env::remove_var("LITELLM_BASE_URL"),
                }
            }
        }
        let _restore = RestoreUrl(crate::core::child_env::var("LITELLM_BASE_URL").ok());
        crate::core::child_env::remove_var("LITELLM_BASE_URL");
        let usable = |config: &AppConfig| {
            let mut agents = vec![
                detection(AgentType::LiteLlm, false),
                detection(AgentType::Codex, false),
            ];
            apply_configured_status(&mut agents, config);
            agents
                .into_iter()
                .filter(|agent| agent.enabled && (agent.installed || agent.runtime_available))
                .map(|agent| agent.agent_type)
                .collect::<Vec<_>>()
        };

        let mut config = crate::core::config::default_config();
        assert!(usable(&config).is_empty(), "nothing declared");
        config.agents.lite_llm.base_url = Some("  ".into());
        assert!(
            usable(&config).is_empty(),
            "a blank address declares nothing"
        );

        config.agents.lite_llm.base_url = Some("https://proxy.example.test".into());
        assert_eq!(usable(&config), vec![AgentType::LiteLlm]);
        config.disabled_agents.push(AgentType::LiteLlm);
        assert!(usable(&config).is_empty(), "switched off in Settings");

        config.disabled_agents.clear();
        config.agents.lite_llm.base_url = None;
        crate::core::child_env::set_var("LITELLM_BASE_URL", " 0.0.0.0 ");
        assert!(usable(&config).is_empty(), "a bind address names no proxy");
        crate::core::child_env::set_var("LITELLM_BASE_URL", "https://proxy.example.test");
        assert_eq!(usable(&config), vec![AgentType::LiteLlm]);
    }

    /// KT-2336 — an Ollama answering elsewhere is runnable without a binary
    /// here; one that does not answer is not.
    #[tokio::test]
    async fn an_ollama_server_that_answers_is_runnable_without_a_local_binary() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/api/version"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({"version": "0.21.0"})),
            )
            .mount(&server)
            .await;
        let up = probe_ollama_server(&server.uri()).await;
        assert!(up.available);
        assert!(up.command.is_empty(), "nothing to spawn: it is a server");
        assert_eq!(up.version.as_deref(), Some("0.21.0"));

        let refusing = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/api/version"))
            .respond_with(wiremock::ResponseTemplate::new(404))
            .mount(&refusing)
            .await;
        assert!(!probe_ollama_server(&refusing.uri()).await.available);

        // Something else answering 200 on that port is not Ollama.
        let other = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/api/version"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string("ok"))
            .mount(&other)
            .await;
        assert!(!probe_ollama_server(&other.uri()).await.available);

        // wiremock pools a dropped server, still listening: free a port instead.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .unwrap()
            .port();
        assert!(
            !probe_ollama_server(&format!("http://127.0.0.1:{port}"))
                .await
                .available
        );
    }

    #[test]
    #[serial]
    fn agent_files_follow_the_last_detection_and_never_a_cold_cache() {
        // KT-971 — no sweep yet: every CLI keeps its files.
        let saved = DETECT_ALL_CACHE.lock().unwrap().value.take();
        assert!(installed_or_unknown(&AgentType::Kiro));

        DETECT_ALL_CACHE.lock().unwrap().value = Some((
            vec![
                detection(AgentType::ClaudeCode, true),
                detection(AgentType::Kiro, false),
            ],
            Instant::now(),
        ));
        assert!(installed_or_unknown(&AgentType::ClaudeCode));
        assert!(!installed_or_unknown(&AgentType::Kiro));
        assert!(
            !installed_or_unknown(&AgentType::GeminiCli),
            "not found = not installed"
        );

        // A test that needs every CLI's files is not told otherwise by a sweep
        // another test completes meanwhile.
        {
            let _cold = hold_cold_detection();
            assert!(installed_or_unknown(&AgentType::Kiro));
        }
        assert!(!installed_or_unknown(&AgentType::Kiro));

        DETECT_ALL_CACHE.lock().unwrap().value = saved;
    }

    #[test]
    fn vibe_auth_is_delegated_to_the_cli_keyring() {
        let config = crate::core::config::default_config();
        let status = agent_auth_status(&AgentType::Vibe, &config);
        assert_eq!(status.ready, Some(true));
        assert_eq!(status.setup_command, Some("vibe --setup"));
    }

    use crate::db::external_api_connections::{
        LITELLM_CREDENTIAL_SLUG as LITELLM_SLUG, NVIDIA_CREDENTIAL_SLUG as NVIDIA_SLUG,
    };

    fn config_with_key(provider: &str, value: &str) -> AppConfig {
        let mut config = crate::core::config::default_config();
        config.tokens.keys.retain(|key| key.provider != provider);
        config.tokens.keys.push(crate::models::ApiKey {
            id: format!("test-{provider}"),
            name: provider.to_string(),
            provider: provider.to_string(),
            value: value.to_string(),
            active: true,
        });
        config
    }

    fn nvidia_detection() -> AgentDetection {
        serde_json::from_value(serde_json::json!({
            "name": "NVIDIA", "agent_type": AgentType::Nvidia, "installed": true,
            "path": null, "version": null, "latest_version": null, "origin": "api",
            "install_command": null, "host_managed": false, "host_label": null,
            "runtime_available": true, "rtk_available": false,
            "rtk_hook_configured": false, "runtime_warning": null,
        }))
        .expect("a minimal NVIDIA detection")
    }

    /// KT-2031 — the hosted NVIDIA endpoint refuses an anonymous call, so a
    /// detection with no resolvable key must not read as ready, and must say
    /// why in a code the Agents settings render as "API key required".
    #[test]
    fn nvidia_without_a_key_is_not_auth_ready() {
        let mut config = crate::core::config::default_config();
        config.tokens.keys.retain(|key| key.provider != NVIDIA_SLUG);
        let status = agent_auth_status(&AgentType::Nvidia, &config);
        assert_eq!(status.ready, Some(false));
        assert_eq!(status.reason, Some(AUTH_REASON_API_KEY_MISSING));

        let mut detections = vec![nvidia_detection()];
        apply_configured_status(&mut detections, &config);
        assert_eq!(detections[0].auth_ready, Some(false));
        assert_eq!(
            detections[0].auth_reason.as_deref(),
            Some(AUTH_REASON_API_KEY_MISSING)
        );

        // A blank or inactive key resolves nothing either.
        let blank = config_with_key(NVIDIA_SLUG, "   ");
        assert_eq!(
            agent_auth_status(&AgentType::Nvidia, &blank).ready,
            Some(false)
        );
        let mut inactive = config_with_key(NVIDIA_SLUG, "nvapi-test");
        inactive
            .tokens
            .keys
            .iter_mut()
            .for_each(|k| k.active = false);
        assert_eq!(
            agent_auth_status(&AgentType::Nvidia, &inactive).ready,
            Some(false)
        );
    }

    #[test]
    fn nvidia_with_a_key_stays_auth_ready_and_never_echoes_it() {
        let config = config_with_key(NVIDIA_SLUG, "nvapi-secret-value");
        let status = agent_auth_status(&AgentType::Nvidia, &config);
        assert_eq!(status.ready, Some(true));
        assert_eq!(status.reason, None);

        let mut detections = vec![nvidia_detection()];
        apply_configured_status(&mut detections, &config);
        assert_eq!(detections[0].auth_ready, Some(true));
        assert_eq!(detections[0].auth_reason, None);
        let wire = serde_json::to_string(&detections[0]).unwrap();
        assert!(!wire.contains("nvapi-secret-value"));
    }

    /// The rule is per preset: a LiteLLM proxy without a master key accepts an
    /// anonymous call, so no key is not proof it cannot run.
    #[test]
    fn litellm_may_run_keyless_and_stays_ready() {
        let mut config = crate::core::config::default_config();
        config
            .tokens
            .keys
            .retain(|key| key.provider != LITELLM_SLUG);
        let keyless = agent_auth_status(&AgentType::LiteLlm, &config);
        assert_eq!(keyless.ready, Some(true));
        assert_eq!(keyless.reason, None);

        let keyed = config_with_key(LITELLM_SLUG, "sk-proxy");
        assert_eq!(
            agent_auth_status(&AgentType::LiteLlm, &keyed).ready,
            Some(true)
        );
    }

    #[test]
    fn config_alone_does_not_decide_the_kiro_login() {
        let config = crate::core::config::default_config();
        let kiro = agent_auth_status(&AgentType::Kiro, &config);
        assert_eq!(
            kiro.ready, None,
            "configuration alone cannot verify the CLI login"
        );
        assert_eq!(kiro.setup_command, Some("kiro-cli login"));
        assert_eq!(
            agent_auth_status(&AgentType::CopilotCli, &config).ready,
            None
        );
        for agent in [AgentType::ClaudeCode, AgentType::Codex, AgentType::Ollama] {
            let status = agent_auth_status(&agent, &config);
            assert_eq!(status.ready, Some(true), "{agent:?}");
            assert_eq!(status.setup_command, None, "{agent:?}");
        }
    }

    #[test]
    #[serial]
    fn gemini_without_auth_reports_setup_requirement() {
        const AUTH_ENV: [&str; 8] = [
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "GOOGLE_GENAI_USE_VERTEXAI",
            "GOOGLE_CLOUD_PROJECT",
            "GOOGLE_CLOUD_LOCATION",
            "GOOGLE_GENAI_USE_GCA",
            "GEMINI_CLI_USE_COMPUTE_ADC",
        ];
        let temp = tempfile::tempdir().unwrap();
        let original_home = crate::core::child_env::var_os("KRONN_HOST_HOME");
        let original_auth = AUTH_ENV.map(crate::core::child_env::var_os::<&str>);
        crate::core::child_env::set_var("KRONN_HOST_HOME", temp.path());
        for name in AUTH_ENV {
            crate::core::child_env::remove_var(name);
        }

        let mut config = crate::core::config::default_config();
        config.tokens.disabled_overrides.push("google".to_string());
        let status = agent_auth_status(&AgentType::GeminiCli, &config);

        let directory = temp.path().join(".gemini");
        std::fs::create_dir(&directory).unwrap();
        let settings = directory.join("settings.json");
        std::fs::write(
            &settings,
            r#"{"security":{"auth":{"selectedType":"gemini-api-key"}}}"#,
        )
        .unwrap();
        let detected = |stored| {
            let mut agent = detection(AgentType::GeminiCli, true);
            agent.auth_ready = stored;
            apply_configured_status(std::slice::from_mut(&mut agent), &config);
            agent.auth_ready
        };
        let present = detected(Some(true));
        let unknown = detected(None);
        let at_launch = agent_auth_status(&AgentType::GeminiCli, &config);
        std::fs::write(
            &settings,
            r#"{"security":{"auth":{"selectedType":"oauth-personal"}}}"#,
        )
        .unwrap();
        let other_mode = detected(Some(true));
        std::fs::write(&settings, r#"{"mcpServers":false}"#).unwrap();
        let malformed = detected(Some(true));

        match original_home {
            Some(value) => crate::core::child_env::set_var("KRONN_HOST_HOME", value),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }
        for (name, value) in AUTH_ENV.into_iter().zip(original_auth) {
            match value {
                Some(value) => crate::core::child_env::set_var(name, value),
                None => crate::core::child_env::remove_var(name),
            }
        }

        assert_eq!(status.ready, Some(false));
        assert_eq!(status.setup_command, Some("gemini"));
        assert_eq!(present, Some(true));
        assert_eq!(unknown, None);
        assert_eq!(at_launch.ready, None);
        assert_eq!(other_mode, Some(false));
        assert_eq!(malformed, Some(false));
    }

    #[test]
    fn opencode_auth_file_ready_true_when_any_provider_configured() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("auth.json");
        std::fs::write(&path, r#"{"anthropic":{"type":"api","key":"sk-x"}}"#).unwrap();
        assert!(opencode_auth_file_ready(&path));
    }

    #[test]
    fn opencode_auth_file_ready_false_when_missing_empty_or_invalid() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!opencode_auth_file_ready(&temp.path().join("missing.json")));

        let empty = temp.path().join("empty.json");
        std::fs::write(&empty, "{}").unwrap();
        assert!(!opencode_auth_file_ready(&empty));

        let invalid = temp.path().join("invalid.json");
        std::fs::write(&invalid, "not json").unwrap();
        assert!(!opencode_auth_file_ready(&invalid));
    }

    /// A missing auth file is not evidence of "not ready": OpenCode also
    /// accepts environment credentials, `.env`/provider config, and local or
    /// no-auth providers (Ollama, LM Studio, a self-hosted endpoint) that
    /// Kronn cannot see from this filesystem check alone. Reporting
    /// `Some(false)` here would disable a runtime that may well work — the
    /// honest answer is "unknown, assume runnable" (`None`). The setup
    /// command stays a hint regardless, never a blocking claim.
    #[test]
    #[serial]
    fn opencode_missing_auth_file_is_unknown_not_blocked() {
        let temp = tempfile::tempdir().unwrap();
        let original_home = crate::core::child_env::var_os("KRONN_HOST_HOME");
        crate::core::child_env::set_var("KRONN_HOST_HOME", temp.path());

        let config = crate::core::config::default_config();
        let status = agent_auth_status(&AgentType::OpenCode, &config);

        match original_home {
            Some(value) => crate::core::child_env::set_var("KRONN_HOST_HOME", value),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }

        assert_eq!(
            status.ready, None,
            "a missing auth file must never claim credentials are absent"
        );
        assert_ne!(status.ready, Some(false));
        assert_eq!(status.setup_command, Some("opencode auth login"));
    }

    /// An empty (`{}`) or unparsable auth file is the same "no answer from
    /// this file" signal as a missing one — not a confirmed negative. A
    /// half-written file (crash mid-`opencode auth login`) or a file left
    /// over from a removed provider says nothing about environment
    /// credentials or local/no-auth providers configured elsewhere.
    #[test]
    #[serial]
    fn opencode_invalid_or_empty_auth_file_is_unknown_not_blocked() {
        let temp = tempfile::tempdir().unwrap();
        let opencode_dir = temp.path().join(".local/share/opencode");
        std::fs::create_dir_all(&opencode_dir).unwrap();
        let original_home = crate::core::child_env::var_os("KRONN_HOST_HOME");
        crate::core::child_env::set_var("KRONN_HOST_HOME", temp.path());
        let config = crate::core::config::default_config();

        std::fs::write(opencode_dir.join("auth.json"), "{}").unwrap();
        let empty_status = agent_auth_status(&AgentType::OpenCode, &config);

        std::fs::write(opencode_dir.join("auth.json"), "not json").unwrap();
        let invalid_status = agent_auth_status(&AgentType::OpenCode, &config);

        match original_home {
            Some(value) => crate::core::child_env::set_var("KRONN_HOST_HOME", value),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }

        assert_eq!(empty_status.ready, None);
        assert_eq!(invalid_status.ready, None);
    }

    /// Environment credentials and local/no-auth providers are exactly the
    /// cases Kronn cannot see by reading `auth.json` alone. Setting a
    /// provider env var with no auth file present must not flip the status
    /// to a confirmed negative — it stays the same honest "unknown".
    #[test]
    #[serial]
    fn opencode_env_or_local_provider_credentials_are_not_second_guessed() {
        let temp = tempfile::tempdir().unwrap();
        let original_home = crate::core::child_env::var_os("KRONN_HOST_HOME");
        let original_key = crate::core::child_env::var_os("ANTHROPIC_API_KEY");
        crate::core::child_env::set_var("KRONN_HOST_HOME", temp.path());
        crate::core::child_env::set_var("ANTHROPIC_API_KEY", "sk-env-configured");

        let config = crate::core::config::default_config();
        let status = agent_auth_status(&AgentType::OpenCode, &config);

        match original_home {
            Some(value) => crate::core::child_env::set_var("KRONN_HOST_HOME", value),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }
        match original_key {
            Some(value) => crate::core::child_env::set_var("ANTHROPIC_API_KEY", value),
            None => crate::core::child_env::remove_var("ANTHROPIC_API_KEY"),
        }

        assert_ne!(
            status.ready,
            Some(false),
            "env-based or local/no-auth provider credentials must remain runnable"
        );
    }

    /// The one unambiguous positive: a real, non-empty auth file is a
    /// confirmed signal, not just "unknown but assumed runnable".
    #[test]
    #[serial]
    fn opencode_with_auth_file_is_confirmed_ready() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(temp.path().join(".local/share/opencode")).unwrap();
        std::fs::write(
            temp.path().join(".local/share/opencode/auth.json"),
            r#"{"opencode":{"type":"api","key":"sk-zen"}}"#,
        )
        .unwrap();
        let original_home = crate::core::child_env::var_os("KRONN_HOST_HOME");
        crate::core::child_env::set_var("KRONN_HOST_HOME", temp.path());

        let config = crate::core::config::default_config();
        let status = agent_auth_status(&AgentType::OpenCode, &config);

        match original_home {
            Some(value) => crate::core::child_env::set_var("KRONN_HOST_HOME", value),
            None => crate::core::child_env::remove_var("KRONN_HOST_HOME"),
        }

        assert_eq!(status.ready, Some(true));
    }

    #[test]
    #[serial]
    fn host_is_macos_detects_env_var() {
        crate::core::child_env::set_var("KRONN_HOST_OS", "macOS");
        assert!(host_is_macos(), "Should detect macOS from KRONN_HOST_OS");
        crate::core::child_env::remove_var("KRONN_HOST_OS");
    }

    #[test]
    #[serial]
    fn host_is_macos_case_insensitive() {
        crate::core::child_env::set_var("KRONN_HOST_OS", "MACOS");
        assert!(host_is_macos(), "Should be case-insensitive");
        crate::core::child_env::remove_var("KRONN_HOST_OS");
    }

    #[test]
    #[serial]
    fn host_is_not_macos_on_linux() {
        crate::core::child_env::set_var("KRONN_HOST_OS", "Linux");
        assert!(!host_is_macos(), "Linux should not be detected as macOS");
        crate::core::child_env::remove_var("KRONN_HOST_OS");
    }

    #[test]
    #[serial]
    fn host_is_not_macos_when_unset() {
        crate::core::child_env::remove_var("KRONN_HOST_OS");
        // With no override, detection falls back to the REAL host OS. Assert
        // against the actual build target so this is correct whether the suite
        // runs on Linux (CI/Docker) OR natively on macOS — the latter is now a
        // supported Mac dev path (`./kronn start-dev`), where a hardcoded
        // `!host_is_macos()` would wrongly fail.
        assert_eq!(
            host_is_macos(),
            cfg!(target_os = "macos"),
            "unset env should fall back to the real host OS"
        );
    }

    // ─── run_shell_cmd ───────────────────────────────────────────────────────

    #[tokio::test]
    async fn run_shell_cmd_echo_hello() {
        let output = super::run_shell_cmd("echo hello")
            .await
            .expect("run_shell_cmd should succeed");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("hello"),
            "stdout should contain 'hello', got: {}",
            stdout
        );
    }

    // ─── detect_all cache (boot-hang fix) ────────────────────────────────────

    #[tokio::test]
    #[serial]
    async fn detect_all_cached_serves_fresh_entry_without_resweeping() {
        // Seed a fresh sentinel: an EMPTY sweep, which a real `detect_all`
        // never produces (it lists every KNOWN_AGENT). If `detect_all_cached`
        // returns empty, it served the cache instead of spawning subprocesses.
        {
            let mut g = DETECT_ALL_CACHE.lock().unwrap();
            g.value = Some((Vec::new(), Instant::now()));
            g.refreshing = false;
        }
        let hit = detect_all_cached(false).await;
        assert!(
            hit.is_empty(),
            "within TTL the cached sweep must be served as-is (no re-probe)"
        );
        invalidate_detect_cache(); // leave the static clean for other tests
    }

    #[test]
    #[serial]
    fn a_sweep_cancelled_with_its_runtime_does_not_block_the_next_caller() {
        invalidate_detect_cache();
        DETECT_ALL_CACHE.lock().unwrap().refreshing = false;
        let runtime = || {
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap()
        };
        let first = runtime();
        let waited = first.block_on(async {
            let sweep = detect_all_cached_with(false, std::future::pending);
            tokio::time::timeout(std::time::Duration::from_millis(50), sweep).await
        });
        assert!(waited.is_err(), "the sweep never ends");
        drop(first);

        let next = runtime().block_on(async {
            let sweep = detect_all_cached_with(false, || async { Vec::new() });
            tokio::time::timeout(std::time::Duration::from_secs(5), sweep).await
        });
        assert!(
            next.is_ok(),
            "the next caller waits on a sweep that is gone"
        );
        invalidate_detect_cache();
    }

    #[tokio::test]
    #[serial]
    async fn invalidate_detect_cache_drops_the_entry() {
        {
            let mut g = DETECT_ALL_CACHE.lock().unwrap();
            g.value = Some((Vec::new(), Instant::now()));
            g.refreshing = false;
        }
        let key = (vec!["test-npx".into()], std::path::PathBuf::from("."));
        RUNTIME_CACHE
            .lock()
            .unwrap()
            .insert(key.clone(), (RuntimeProbe::default(), Instant::now()));
        invalidate_detect_cache();
        assert!(
            DETECT_ALL_CACHE.lock().unwrap().value.is_none(),
            "invalidate must drop the cached entry so the next call re-probes",
        );
        assert!(!RUNTIME_CACHE.lock().unwrap().contains_key(&key));
    }

    #[tokio::test]
    #[serial]
    async fn stale_detection_is_served_immediately_and_refreshed_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        {
            let mut cache = DETECT_ALL_CACHE.lock().unwrap();
            cache.value = Some((
                Vec::new(),
                Instant::now() - DETECT_ALL_TTL - std::time::Duration::from_secs(1),
            ));
            cache.refreshing = false;
            cache.generation = cache.generation.wrapping_add(1);
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let mut completed = DETECT_ALL_REFRESHED.subscribe();
        let make_detection = || {
            let calls = calls.clone();
            let started = started.clone();
            let release = release.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                started.notify_one();
                release.notified().await;
                Vec::new()
            }
        };

        let before = Instant::now();
        let (first, second) = tokio::join!(
            detect_all_cached_with(false, &make_detection),
            detect_all_cached_with(false, &make_detection),
        );
        assert!(first.is_empty() && second.is_empty());
        assert!(
            before.elapsed() < std::time::Duration::from_millis(100),
            "stale callers must not wait for the refresh"
        );

        started.notified().await;
        assert_eq!(
            calls.load(Ordering::SeqCst),
            1,
            "concurrent stale reads must share one refresh"
        );
        release.notify_one();
        completed.changed().await.unwrap();
        invalidate_detect_cache();
    }

    #[tokio::test]
    #[serial]
    async fn concurrent_cold_reads_share_one_detection() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        {
            let mut cache = DETECT_ALL_CACHE.lock().unwrap();
            cache.value = None;
            cache.refreshing = false;
            cache.generation = cache.generation.wrapping_add(1);
        }
        let calls = Arc::new(AtomicUsize::new(0));
        let make_detection = || {
            let calls = calls.clone();
            async move {
                calls.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                Vec::new()
            }
        };

        let (first, second) = tokio::join!(
            detect_all_cached_with(false, &make_detection),
            detect_all_cached_with(false, &make_detection),
        );
        assert!(first.is_empty() && second.is_empty());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        invalidate_detect_cache();
    }

    #[test]
    fn disabled_kiro_keeps_the_sign_in_result_from_the_cached_sweep() {
        let mut agents = one_detection();
        let mut config = crate::core::config::default_config();
        config.disabled_agents.push(AgentType::Kiro);
        for answer in [Some(false), Some(true), None] {
            agents[0].auth_ready = answer;
            apply_configured_status(&mut agents, &config);
            assert!(!agents[0].enabled);
            assert_eq!(agents[0].auth_ready, answer);
            assert_eq!(
                agents[0].auth_setup_command.as_deref(),
                Some("kiro-cli login")
            );
        }
    }

    #[cfg(unix)] // Runs a POSIX shell fixture with executable mode bits.
    #[tokio::test]
    async fn detected_kiro_uses_its_own_login_without_returning_the_identity() {
        let dir = tempfile::tempdir().unwrap();
        let binary = fake_cli(dir.path(), "3.1.0");
        let fixture = AgentDef {
            name: "Kiro",
            agent_type: AgentType::Kiro,
            binary: binary.to_str().unwrap(),
            origin: "test",
            install_cmd: "",
        };
        for (command, expected) in [
            ("echo 'Not logged in' >&2; exit 1", Some(false)),
            ("echo 'fixture@example.test'", Some(true)),
            ("echo 'unrecognized subcommand' >&2; exit 2", None),
        ] {
            crate::core::test_mode::write_executable(&binary, format!(
                "#!/bin/sh\ncase \"$1\" in --version) echo '3.1.0';; whoami) {command};; *) exit 2;; esac\n"
            ));
            let mut agent = detect_agent(&fixture).await;
            apply_configured_status(
                std::slice::from_mut(&mut agent),
                &crate::core::config::default_config(),
            );
            assert!(agent.installed);
            assert_eq!(agent.auth_ready, expected);
            assert!(!serde_json::to_string(&agent)
                .unwrap()
                .contains("fixture@example.test"));
        }
    }

    /// One detected agent, to tell a kept list from an empty one.
    fn one_detection() -> Vec<AgentDetection> {
        vec![serde_json::from_value(serde_json::json!({
            "name": "Kiro", "agent_type": AgentType::Kiro, "installed": true,
            "path": null, "version": null, "latest_version": null, "origin": "test",
            "install_command": null, "host_managed": false, "host_label": null,
            "runtime_available": true, "auth_ready": null, "auth_setup_command": null,
            "rtk_available": false, "rtk_hook_configured": false, "runtime_warning": null,
        }))
        .expect("a minimal detection")]
    }

    fn reset_detect_cache(value: Option<(Vec<AgentDetection>, Instant)>) {
        let mut cache = DETECT_ALL_CACHE.lock().unwrap();
        cache.value = value;
        cache.refreshing = false;
        cache.generation = cache.generation.wrapping_add(1);
    }

    /// A sweep factory whose n-th call (from 1) runs `sweep(n)`, and the
    /// number of sweeps it started.
    fn counted_sweeps<F>(
        sweep: impl Fn(usize) -> F + Send + Sync + 'static,
    ) -> (
        impl Fn() -> F + Send + Sync + Clone + 'static,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    )
    where
        F: std::future::Future<Output = Vec<AgentDetection>> + Send + 'static,
    {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let sweep = std::sync::Arc::new(sweep);
        let counter = calls.clone();
        (
            move || sweep(counter.fetch_add(1, Ordering::SeqCst) + 1),
            calls,
        )
    }

    /// The caller's answer, or the panic it died of, within five seconds.
    async fn caller_outcome(
        caller: tokio::task::JoinHandle<Vec<AgentDetection>>,
    ) -> Vec<AgentDetection> {
        tokio::time::timeout(std::time::Duration::from_secs(5), caller)
            .await
            .expect("the caller ends")
            .expect("the caller does not panic")
    }

    fn two_detections() -> Vec<AgentDetection> {
        [one_detection(), one_detection()].concat()
    }

    #[tokio::test]
    #[serial]
    async fn a_detection_that_panics_once_gives_the_caller_the_next_sweep_s_list() {
        use std::sync::atomic::Ordering;
        reset_detect_cache(None);
        let (detect, sweeps) = counted_sweeps(|call| async move {
            assert!(call > 1, "the first sweep dies");
            one_detection()
        });

        let list = caller_outcome(tokio::spawn(detect_all_cached_with(false, detect))).await;

        assert_eq!(list.len(), 1, "the list of the sweep that ended");
        assert_eq!(sweeps.load(Ordering::SeqCst), 2);
        invalidate_detect_cache();
    }

    #[tokio::test]
    #[serial]
    async fn a_caller_invalidated_mid_sweep_gets_the_list_of_the_new_sweep() {
        use std::sync::atomic::Ordering;
        use std::sync::Arc;
        reset_detect_cache(None);
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let (detect, sweeps) = {
            let (started, release) = (started.clone(), release.clone());
            counted_sweeps(move |call| {
                let (started, release) = (started.clone(), release.clone());
                async move {
                    if call > 1 {
                        return two_detections();
                    }
                    started.notify_one();
                    release.notified().await;
                    // Read before the invalidation: nobody may be served this.
                    one_detection()
                }
            })
        };
        let caller = tokio::spawn(detect_all_cached_with(false, detect));
        started.notified().await;
        // An install ended while the sweep ran: twice, as two installs would.
        invalidate_detect_cache();
        invalidate_detect_cache();
        release.notify_one();

        let list = caller_outcome(caller).await;

        assert_eq!(list.len(), 2, "the sweep started after the invalidation");
        assert_eq!(sweeps.load(Ordering::SeqCst), 2);
        let cached = DETECT_ALL_CACHE.lock().unwrap().value.clone();
        assert_eq!(cached.map(|(list, _)| list.len()), Some(2));
        invalidate_detect_cache();
    }

    #[tokio::test]
    #[serial]
    async fn callers_of_a_discarded_sweep_share_the_next_one() {
        use std::sync::atomic::Ordering;
        use std::sync::Arc;
        reset_detect_cache(None);
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let (detect, sweeps) = {
            let (started, release) = (started.clone(), release.clone());
            counted_sweeps(move |call| {
                let (started, release) = (started.clone(), release.clone());
                async move {
                    if call > 1 {
                        tokio::task::yield_now().await;
                        return two_detections();
                    }
                    started.notify_one();
                    release.notified().await;
                    one_detection()
                }
            })
        };
        let starter = tokio::spawn(detect_all_cached_with(false, detect.clone()));
        started.notified().await;
        invalidate_detect_cache();
        // A second caller arrives on the sweep that will be discarded.
        let waiter = tokio::spawn(detect_all_cached_with(false, detect));
        tokio::task::yield_now().await;
        assert_eq!(
            sweeps.load(Ordering::SeqCst),
            1,
            "it waits on the running sweep, it does not start its own"
        );
        release.notify_one();

        let (first, second) = (caller_outcome(starter).await, caller_outcome(waiter).await);

        assert_eq!((first.len(), second.len()), (2, 2));
        assert_eq!(
            sweeps.load(Ordering::SeqCst),
            2,
            "the discarded sweep, then one sweep for both callers"
        );
        invalidate_detect_cache();
    }

    #[tokio::test]
    #[serial]
    async fn a_forced_caller_whose_sweep_dies_gets_the_previous_list_and_a_new_sweep() {
        use std::sync::atomic::Ordering;
        let expired = Instant::now() - DETECT_ALL_TTL - std::time::Duration::from_secs(1);
        reset_detect_cache(Some((one_detection(), expired)));
        let mut completed = DETECT_ALL_REFRESHED.subscribe();
        let (detect, sweeps) = counted_sweeps(|call| async move {
            assert!(call > 1, "the first sweep dies");
            two_detections()
        });

        let list = caller_outcome(tokio::spawn(detect_all_cached_with(true, detect))).await;

        assert_eq!(list.len(), 1, "the previous sweep, a real list");
        // The refresh it left running stores the new list.
        while DETECT_ALL_CACHE.lock().unwrap().refreshing {
            completed.changed().await.unwrap();
        }
        assert_eq!(sweeps.load(Ordering::SeqCst), 2);
        let cached = DETECT_ALL_CACHE.lock().unwrap().value.clone();
        assert_eq!(cached.map(|(list, _)| list.len()), Some(2));
        invalidate_detect_cache();
    }

    #[tokio::test(start_paused = true)]
    #[serial]
    async fn a_detection_that_keeps_dying_is_restarted_further_and_further_apart() {
        use std::sync::{Arc, Mutex};
        reset_detect_cache(None);
        let starts = Arc::new(Mutex::new(Vec::new()));
        let (detect, _) = {
            let starts = starts.clone();
            counted_sweeps(move |call| {
                starts.lock().unwrap().push(tokio::time::Instant::now());
                async move {
                    assert!(call > 5, "five sweeps die in a row");
                    one_detection()
                }
            })
        };

        let list = caller_outcome(tokio::spawn(detect_all_cached_with(false, detect))).await;

        assert_eq!(list.len(), 1, "still the list of a sweep that ended");
        let starts = starts.lock().unwrap().clone();
        let gaps: Vec<u128> = starts
            .windows(2)
            .map(|pair| (pair[1] - pair[0]).as_millis())
            .collect();
        assert_eq!(gaps, vec![100, 200, 400, 800, 1600]);
        invalidate_detect_cache();
    }

    #[test]
    fn the_wait_before_a_restart_is_capped() {
        use std::time::Duration;
        assert_eq!(restart_backoff(0), Duration::ZERO);
        assert_eq!(restart_backoff(1), Duration::from_millis(100));
        assert_eq!(restart_backoff(6), Duration::from_millis(3200));
        assert_eq!(restart_backoff(7), Duration::from_secs(5));
        assert_eq!(restart_backoff(u32::MAX), Duration::from_secs(5));
    }

    #[tokio::test(start_paused = true)]
    #[serial]
    async fn a_caller_cancelled_while_it_waits_to_restart_leaves_no_sweep_announced() {
        reset_detect_cache(None);
        let (detect, sweeps) = counted_sweeps(|_| async { panic!("the sweep dies") });
        let caller = tokio::spawn(detect_all_cached_with(false, detect));
        // Past the first sweep, inside the wait before the second.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(sweeps.load(std::sync::atomic::Ordering::SeqCst), 1);

        caller.abort();
        let _ = caller.await;

        assert!(
            !DETECT_ALL_CACHE.lock().unwrap().refreshing,
            "no sweep is announced as running"
        );
        invalidate_detect_cache();
    }

    #[tokio::test(start_paused = true)]
    #[serial]
    async fn a_caller_arriving_while_the_starter_waits_to_restart_starts_no_sweep() {
        use std::sync::atomic::Ordering;
        reset_detect_cache(None);
        let (detect, sweeps) = counted_sweeps(|call| async move {
            assert!(call > 1, "the first sweep dies");
            two_detections()
        });
        let starter = tokio::spawn(detect_all_cached_with(false, detect.clone()));
        // Past the first sweep, inside the wait before the second.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let arriving = tokio::spawn(detect_all_cached_with(false, detect));
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        assert_eq!(
            sweeps.load(Ordering::SeqCst),
            1,
            "it waits with the starter"
        );

        let (first, second) = (
            caller_outcome(starter).await,
            caller_outcome(arriving).await,
        );

        assert_eq!((first.len(), second.len()), (2, 2));
        assert_eq!(sweeps.load(Ordering::SeqCst), 2);
        invalidate_detect_cache();
    }

    #[tokio::test]
    #[serial]
    async fn a_first_sweep_starts_at_once() {
        use std::future::Future;
        use std::sync::atomic::Ordering;
        reset_detect_cache(None);
        let (detect, sweeps) = counted_sweeps(|_| async { one_detection() });
        let mut caller = Box::pin(detect_all_cached_with(false, detect));
        let waker = std::task::Waker::noop();
        let mut context = std::task::Context::from_waker(waker);

        // One poll, no timer in between: the sweep is already handed over.
        assert!(caller.as_mut().poll(&mut context).is_pending());
        assert_eq!(sweeps.load(Ordering::SeqCst), 1);

        assert_eq!(caller.await.len(), 1);
        invalidate_detect_cache();
    }

    #[tokio::test(start_paused = true)]
    #[serial]
    async fn a_refresh_over_budget_keeps_the_previous_list_and_ends() {
        let expired = Instant::now() - DETECT_ALL_TTL - std::time::Duration::from_secs(1);
        reset_detect_cache(Some((one_detection(), expired)));
        let mut completed = DETECT_ALL_REFRESHED.subscribe();
        let began = tokio::time::Instant::now();

        let list = detect_all_cached_with(false, std::future::pending).await;

        assert_eq!(list.len(), 1, "served at once");
        assert!(DETECT_ALL_CACHE.lock().unwrap().refreshing);
        tokio::time::timeout(std::time::Duration::from_secs(120), completed.changed())
            .await
            .expect("the refresh gives up")
            .unwrap();
        assert!(began.elapsed() >= DETECT_ALL_BUDGET);
        let cache = DETECT_ALL_CACHE.lock().unwrap();
        assert!(!cache.refreshing);
        assert_eq!(cache.value.as_ref().map(|(list, _)| list.len()), Some(1));
        drop(cache);
        invalidate_detect_cache();
    }

    #[tokio::test]
    #[serial]
    async fn a_waiter_whose_sweep_dies_gets_the_list_of_the_next_sweep() {
        use std::sync::atomic::Ordering;
        use std::sync::Arc;
        reset_detect_cache(None);
        let started = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let (detect, sweeps) = {
            let (started, release) = (started.clone(), release.clone());
            counted_sweeps(move |call| {
                let (started, release) = (started.clone(), release.clone());
                async move {
                    if call > 1 {
                        return two_detections();
                    }
                    started.notify_one();
                    release.notified().await;
                    panic!("the sweep dies");
                }
            })
        };
        let starter = tokio::spawn(detect_all_cached_with(false, detect.clone()));
        started.notified().await;
        let waiter = tokio::spawn(detect_all_cached_with(false, detect));
        tokio::task::yield_now().await;
        assert_eq!(sweeps.load(Ordering::SeqCst), 1, "it waits on that sweep");
        release.notify_one();

        let (first, second) = (caller_outcome(starter).await, caller_outcome(waiter).await);

        assert_eq!((first.len(), second.len()), (2, 2));
        assert_eq!(sweeps.load(Ordering::SeqCst), 2);
        invalidate_detect_cache();
    }

    // ─── check_prerequisite ──────────────────────────────────────────────────

    #[test]
    fn check_prerequisite_sh_exists() {
        assert!(
            super::check_prerequisite("sh"),
            "sh should be available on unix"
        );
    }

    #[test]
    fn check_prerequisite_nonexistent_binary() {
        assert!(
            !super::check_prerequisite("nonexistent_binary_xyz"),
            "nonexistent binary should not be found"
        );
    }

    // ─── install_prerequisite ────────────────────────────────────────────────

    #[test]
    fn install_prerequisite_claude_code_returns_npm() {
        let result = super::install_prerequisite(&AgentType::ClaudeCode);
        assert!(result.is_some(), "ClaudeCode should have a prerequisite");
        assert_eq!(result.unwrap().command, "npm");
    }

    #[test]
    fn install_prerequisite_kiro_returns_none() {
        let result = super::install_prerequisite(&AgentType::Kiro);
        assert!(result.is_none(), "Kiro should have no prerequisite");
    }

    /// KT-2332 — the install routes name a missing program before they ask for
    /// a confirmation; the English sentence agents read is unchanged.
    #[test]
    fn a_missing_install_prerequisite_names_the_program_and_where_to_get_it() {
        let missing = super::missing_install_prerequisite(&AgentType::ClaudeCode, |_| false)
            .expect("npm is missing");
        assert_eq!(
            (missing.command, missing.program, missing.url),
            ("npm", "Node.js", "https://nodejs.org")
        );
        assert_eq!(
            missing.sentence(),
            "Node.js is required. Install it from https://nodejs.org"
        );
        let uv = super::missing_install_prerequisite(&AgentType::Vibe, |cmd| cmd != "uv");
        assert_eq!(uv.map(|missing| missing.program), Some("uv"));
        assert_eq!(
            super::missing_install_prerequisite(&AgentType::ClaudeCode, |cmd| cmd == "npm"),
            None,
            "found on the PATH"
        );
        assert_eq!(
            super::missing_install_prerequisite(&AgentType::Kiro, |_| false),
            None,
            "nothing to look for"
        );
    }

    // ─── BinaryLocation via_wsl flag ────────────────────────────────────────

    #[test]
    fn binary_location_via_wsl_flag() {
        let loc = BinaryLocation {
            path: "/home/user/.local/bin/claude".to_string(),
            host_managed: true,
            via_wsl: true,
        };
        assert!(loc.via_wsl, "WSL-detected binary should have via_wsl=true");
        assert!(loc.host_managed, "WSL binary should be host_managed");
    }

    #[test]
    fn binary_location_local_not_wsl() {
        let loc = BinaryLocation {
            path: "/usr/local/bin/claude".to_string(),
            host_managed: false,
            via_wsl: false,
        };
        assert!(!loc.via_wsl, "Local binary should not have via_wsl");
    }

    // ─── detect_host_label ──────────────────────────────────────────────────

    #[test]
    #[serial]
    fn detect_host_label_from_env() {
        crate::core::child_env::set_var("KRONN_HOST_OS", "WSL");
        assert_eq!(detect_host_label(), "WSL");
        crate::core::child_env::remove_var("KRONN_HOST_OS");
    }

    #[test]
    #[serial]
    fn detect_host_label_ignores_empty_env() {
        crate::core::child_env::set_var("KRONN_HOST_OS", "");
        let label = detect_host_label();
        // Should fall through to platform detection, not return ""
        assert!(!label.is_empty());
        crate::core::child_env::remove_var("KRONN_HOST_OS");
    }

    #[test]
    #[serial]
    fn detect_host_label_ignores_host_value() {
        crate::core::child_env::set_var("KRONN_HOST_OS", "host");
        let label = detect_host_label();
        // "host" is the unresolved default — should fall through
        assert_ne!(label, "host");
        crate::core::child_env::remove_var("KRONN_HOST_OS");
    }

    // ─── WSL detection via WSL_DISTRO_NAME ─────────────────────────────────

    #[test]
    #[serial]
    fn detect_host_label_wsl_via_distro_name() {
        crate::core::child_env::remove_var("KRONN_HOST_OS");
        crate::core::child_env::set_var("WSL_DISTRO_NAME", "Ubuntu");
        let label = detect_host_label();
        crate::core::child_env::remove_var("WSL_DISTRO_NAME");
        // On Linux, should detect WSL from WSL_DISTRO_NAME
        #[cfg(target_os = "linux")]
        assert_eq!(label, "WSL");
        // On other platforms, WSL_DISTRO_NAME is ignored (compile-time gate)
        #[cfg(not(target_os = "linux"))]
        let _ = label;
    }

    // ─── shadowed_installs_in: stale copies hidden by PATH order ────────────

    /// The production 3 s budget is a policy, not what these tests check: a
    /// shell spawn on a loaded test machine can exceed it.
    #[cfg(unix)]
    const TEST_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

    #[cfg(unix)]
    fn fake_cli(dir: &std::path::Path, version: &str) -> std::path::PathBuf {
        let path = dir.join("kronn-shadow-cli");
        crate::core::test_mode::write_executable(
            &path,
            format!("#!/bin/sh\necho '{version} (Fake CLI)'\n"),
        );
        path
    }

    #[cfg(unix)] // creates symlinks through std::os::unix; asserts POSIX mode bits, which Windows does not have
    #[tokio::test]
    async fn shadowed_installs_report_a_later_copy_with_another_version() {
        let root = tempfile::tempdir().unwrap();
        let (native, alias, stale) = (
            root.path().join("native"),
            root.path().join("alias"),
            root.path().join("stale"),
        );
        for dir in [&native, &alias, &stale] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let resolved = fake_cli(&native, "2.1.282");
        // Another PATH entry pointing at the same file is not a second install.
        std::os::unix::fs::symlink(&resolved, alias.join("kronn-shadow-cli")).unwrap();
        let old = fake_cli(&stale, "2.1.207");
        let search = std::env::join_paths([&native, &alias, &stale]).unwrap();

        let shadowed = shadowed_installs_in(
            "kronn-shadow-cli",
            &resolved.to_string_lossy(),
            "2.1.282",
            Some(search),
            TEST_PROBE_TIMEOUT,
        )
        .await;

        assert_eq!(
            shadowed,
            vec![ShadowedInstall {
                path: old.to_string_lossy().to_string(),
                version: "2.1.207".into(),
            }]
        );
    }

    #[cfg(unix)] // asserts POSIX mode bits, which Windows does not have; runs a POSIX shell script fixture
    #[tokio::test]
    async fn shadowed_installs_ignore_a_copy_with_the_same_version() {
        let root = tempfile::tempdir().unwrap();
        let (first, second) = (root.path().join("first"), root.path().join("second"));
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let resolved = fake_cli(&first, "2.1.282");
        fake_cli(&second, "2.1.282");
        let search = std::env::join_paths([&first, &second]).unwrap();

        let shadowed = shadowed_installs_in(
            "kronn-shadow-cli",
            &resolved.to_string_lossy(),
            "2.1.282",
            Some(search),
            TEST_PROBE_TIMEOUT,
        )
        .await;

        assert!(shadowed.is_empty(), "{shadowed:?}");
    }

    // ─── find_binary: Windows extension matching ────────────────────────────

    #[test]
    fn darwin_skip_is_inert_in_native_execution() {
        for name in MACOS_HOST_BIN_SKIP {
            assert!(!should_skip_darwin_host_binary(name, true, true, false));
        }
    }

    #[cfg(unix)] // creates symlinks through std::os::unix; asserts POSIX mode bits, which Windows does not have
    #[test]
    fn binary_resolution_keeps_native_path_and_skips_only_container_host_mount() {
        let root = tempfile::tempdir().unwrap();
        let host = root.path().join("host");
        let linux = root.path().join("linux");
        for dir in [&host, &linux] {
            std::fs::create_dir_all(dir).unwrap();
            std::fs::rename(fake_cli(dir, "0.154.0"), dir.join("codex")).unwrap();
        }
        let paths = Some(std::env::join_paths([&host, &linux]).unwrap());
        let native = find_binary_in_paths(
            "codex",
            paths.clone(),
            Some(root.path().to_path_buf()),
            std::slice::from_ref(&host),
            true,
            false,
        )
        .unwrap();
        assert_eq!(std::path::Path::new(&native.path), host.join("codex"));
        assert!(native.host_managed);

        let container = find_binary_in_paths(
            "codex",
            paths,
            Some(root.path().to_path_buf()),
            std::slice::from_ref(&host),
            true,
            true,
        )
        .unwrap();
        assert_eq!(std::path::Path::new(&container.path), linux.join("codex"));
        assert!(!container.host_managed);

        let only_host = Some(std::env::join_paths([&host]).unwrap());
        assert!(find_binary_in_paths(
            "codex",
            only_host,
            Some(root.path().to_path_buf()),
            std::slice::from_ref(&host),
            true,
            true
        )
        .is_none());
        let empty_path = Some(std::ffi::OsString::new());
        let native_host_dir = find_binary_in_paths(
            "codex",
            empty_path.clone(),
            Some(root.path().to_path_buf()),
            std::slice::from_ref(&host),
            true,
            false,
        )
        .unwrap();
        assert_eq!(
            std::path::Path::new(&native_host_dir.path),
            host.join("codex")
        );
        assert!(find_binary_in_paths(
            "codex",
            empty_path,
            Some(root.path().to_path_buf()),
            &[host],
            true,
            true
        )
        .is_none());
    }

    #[cfg(unix)] // creates symlinks through std::os::unix; asserts POSIX mode bits, which Windows does not have
    #[test]
    fn binary_resolution_scans_host_dirs_when_current_directory_is_unavailable() {
        let root = tempfile::tempdir().unwrap();
        let host = root.path().to_path_buf();
        let binary = host.join("codex");
        std::fs::rename(fake_cli(&host, "0.154.0"), &binary).unwrap();
        let paths = Some(std::env::join_paths([&host]).unwrap());
        let native = find_binary_in_paths(
            "codex",
            paths.clone(),
            None,
            std::slice::from_ref(&host),
            true,
            false,
        )
        .unwrap();
        assert_eq!(std::path::Path::new(&native.path), binary);
        assert!(native.host_managed);
        assert!(find_binary_in_paths("codex", paths, None, &[host], true, true).is_none());
    }

    #[cfg(unix)] // creates symlinks through std::os::unix; asserts POSIX mode bits, which Windows does not have
    #[tokio::test]
    #[serial]
    async fn detection_announces_the_measured_fallback_when_the_cli_is_missing() {
        struct RestorePath(Option<std::ffi::OsString>);
        impl Drop for RestorePath {
            fn drop(&mut self) {
                match &self.0 {
                    Some(value) => crate::core::child_env::set_var("PATH", value),
                    None => crate::core::child_env::remove_var("PATH"),
                }
            }
        }
        let root = tempfile::tempdir().unwrap();
        let npx = root.path().join("npx");
        crate::core::test_mode::write_executable(&npx, "#!/bin/sh\necho 'codex-cli 0.154.0'\n");
        let original_path = RestorePath(std::env::var_os("PATH"));
        let mut paths = vec![root.path().to_path_buf()];
        if let Some(value) = &original_path.0 {
            paths.extend(std::env::split_paths(value));
        }
        crate::core::child_env::set_var("PATH", std::env::join_paths(paths).unwrap());
        let detection = detect_agent(&AgentDef {
            name: "Codex fixture",
            agent_type: AgentType::Codex,
            binary: "kronn-kt665-missing-cli",
            origin: "test",
            install_cmd: "",
        })
        .await;
        assert!(!detection.installed);
        assert!(detection.path.is_none());
        assert!(detection.runtime_available);
        assert_eq!(detection.version.as_deref(), Some("0.154.0"));
        assert_eq!(
            detection.fallback_command,
            Some(vec![
                npx.to_string_lossy().to_string(),
                "--yes".into(),
                "@openai/codex".into()
            ])
        );
    }

    #[cfg(unix)] // creates symlinks through std::os::unix; asserts POSIX mode bits, which Windows does not have
    #[tokio::test]
    #[serial]
    async fn missing_binary_fallback_keeps_command_version_and_refreshes_cache() {
        let root = tempfile::tempdir().unwrap();
        let paths = Some(std::env::join_paths([root.path()]).unwrap());
        assert!(find_binary_in_paths(
            "codex",
            paths,
            Some(root.path().to_path_buf()),
            &[],
            true,
            false
        )
        .is_none());
        let npx = root.path().join("npx with spaces");
        crate::core::test_mode::write_executable(&npx, "#!/bin/sh\n[ \"$1\" = --yes ] && [ \"$2\" = @openai/codex ] && [ \"$3\" = --version ] || exit 1\necho 'codex-cli 0.154.0' >&2\n");
        let invocation = (
            npx.to_string_lossy().to_string(),
            vec!["--yes".into(), "@openai/codex".into()],
            false,
        );
        let probe = probe_npx_invocation(invocation.clone(), false, root.path()).await;
        assert!(probe.available);
        assert_eq!(probe.version.as_deref(), Some("0.154.0"));
        assert_eq!(
            probe.command,
            vec![
                npx.to_string_lossy().to_string(),
                "--yes".into(),
                "@openai/codex".into()
            ]
        );

        crate::core::test_mode::write_executable(&npx, "#!/bin/sh\necho 'codex-cli 0.155.0'\n");
        assert_eq!(
            probe_npx_invocation(invocation.clone(), false, root.path())
                .await
                .version,
            probe.version
        );
        assert_eq!(
            probe_npx_invocation(invocation, true, root.path())
                .await
                .version
                .as_deref(),
            Some("0.155.0")
        );
    }

    #[cfg(unix)] // asserts POSIX mode bits, which Windows does not have; runs a POSIX shell script fixture
    #[tokio::test]
    async fn failed_or_empty_fallback_probe_never_reports_an_error_as_a_version() {
        let root = tempfile::tempdir().unwrap();
        let npx = root.path().join("npx");
        for (script, available) in [("echo 'error 9.9.9' >&2\nexit 1", false), ("exit 0", true)] {
            crate::core::test_mode::write_executable(&npx, format!("#!/bin/sh\n{script}\n"));
            let probe = probe_npx_invocation(
                (npx.to_string_lossy().to_string(), vec![], false),
                true,
                root.path(),
            )
            .await;
            assert_eq!(probe.available, available);
            assert_eq!(probe.version, None);
        }
    }

    #[cfg(unix)] // asserts POSIX mode bits, which Windows does not have; runs a POSIX shell script fixture
    #[tokio::test]
    #[serial]
    async fn fallback_version_is_probed_and_cached_in_the_invocation_directory() {
        let root = tempfile::tempdir().unwrap();
        let other_project = root.path().join("other");
        std::fs::create_dir(&other_project).unwrap();
        std::fs::write(root.path().join("version"), "0.154.0").unwrap();
        std::fs::write(other_project.join("version"), "0.136.0").unwrap();
        let npx = root.path().join("npx");
        crate::core::test_mode::write_executable(&npx, "#!/bin/sh\n/bin/cat version\n");
        let invocation = (npx.to_string_lossy().to_string(), vec![], false);
        assert_eq!(
            probe_npx_invocation(invocation.clone(), false, root.path())
                .await
                .version
                .as_deref(),
            Some("0.154.0")
        );
        assert_eq!(
            probe_npx_invocation(invocation, false, &other_project)
                .await
                .version
                .as_deref(),
            Some("0.136.0")
        );
        let missing = probe_npx_invocation(
            (
                root.path().join("missing").to_string_lossy().to_string(),
                vec![],
                false,
            ),
            true,
            root.path(),
        )
        .await;
        assert!(!missing.available);
        assert!(missing.version.is_none());
    }

    #[test]
    #[serial]
    fn find_binary_matches_cmd_extension() {
        // Create a temp dir with a fake "testbin.cmd" file
        let tmp =
            std::env::temp_dir().join(format!("kronn-test-findbin-cmd-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        std::fs::write(tmp.join("testbin.cmd"), "echo hello").unwrap();

        crate::core::child_env::set_var("KRONN_HOST_BIN", tmp.to_string_lossy().as_ref());
        let result = find_binary("testbin");
        crate::core::child_env::remove_var("KRONN_HOST_BIN");
        let _ = std::fs::remove_dir_all(&tmp);

        assert!(result.is_some(), "Should find testbin via testbin.cmd");
        assert!(result.unwrap().host_managed, "Should be host_managed");
    }

    #[test]
    #[serial]
    fn find_binary_matches_exe_extension() {
        let tmp =
            std::env::temp_dir().join(format!("kronn-test-findbin-exe-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        std::fs::write(tmp.join("testbin.exe"), "fake").unwrap();

        crate::core::child_env::set_var("KRONN_HOST_BIN", tmp.to_string_lossy().as_ref());
        let result = find_binary("testbin");
        crate::core::child_env::remove_var("KRONN_HOST_BIN");
        let _ = std::fs::remove_dir_all(&tmp);

        assert!(result.is_some(), "Should find testbin via testbin.exe");
    }

    #[test]
    #[serial]
    fn find_binary_matches_exact_name() {
        let tmp =
            std::env::temp_dir().join(format!("kronn-test-findbin-exact-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        std::fs::write(tmp.join("testbin"), "fake").unwrap();

        crate::core::child_env::set_var("KRONN_HOST_BIN", tmp.to_string_lossy().as_ref());
        let result = find_binary("testbin");
        crate::core::child_env::remove_var("KRONN_HOST_BIN");
        let _ = std::fs::remove_dir_all(&tmp);

        assert!(result.is_some(), "Should find testbin via exact name");
    }

    /// KT-1189: detection in a test sees the stubs the test wrote and never an
    /// agent CLI installed on the machine, so the result (and the version
    /// probe that would start the real CLI) is the same on every machine.
    #[test]
    #[serial]
    fn detection_in_a_test_never_finds_an_agent_cli_of_the_machine() {
        for name in [
            "claude", "codex", "gemini", "copilot", "vibe", "opencode", "kiro-cli", "ollama",
        ] {
            if let Some(found) = find_binary(name) {
                assert!(
                    crate::core::cmd::is_test_controlled(std::path::Path::new(&found.path)),
                    "{name} resolved to {} outside the directories a test controls",
                    found.path
                );
            }
        }

        let tmp =
            std::env::temp_dir().join(format!("kronn-test-stub-agent-{}", std::process::id()));
        std::fs::create_dir_all(&tmp).unwrap();
        let (name, body) = if cfg!(windows) {
            ("claude.cmd", "@echo stub\r\n")
        } else {
            ("claude", "#!/bin/sh\necho stub\n")
        };
        let stub_path = tmp.join(name);
        crate::core::test_mode::write_executable(&stub_path, body);
        let previous_path = crate::core::child_env::var("PATH").ok();
        let mut search = vec![tmp.clone()];
        search.extend(std::env::split_paths(
            &previous_path.clone().unwrap_or_default(),
        ));
        crate::core::child_env::set_var(
            "PATH",
            std::env::join_paths(search)
                .unwrap()
                .to_string_lossy()
                .as_ref(),
        );
        let stub = find_binary("claude");
        match previous_path {
            Some(path) => crate::core::child_env::set_var("PATH", &path),
            None => crate::core::child_env::remove_var("PATH"),
        }
        let _ = std::fs::remove_dir_all(&tmp);

        let stub = stub.expect("a stub agent under the temporary directory is detected");
        assert!(
            stub.path.contains("kronn-test-stub-agent-"),
            "{}",
            stub.path
        );
    }

    // ─── CopilotCli agent definitions ──────────────────────────────────────

    #[test]
    fn install_prerequisite_copilot_returns_npm() {
        let result = super::install_prerequisite(&AgentType::CopilotCli);
        assert!(result.is_some(), "CopilotCli should have a prerequisite");
        assert_eq!(result.unwrap().command, "npm");
    }

    #[test]
    fn copilot_agent_is_in_known_agents() {
        let found = KNOWN_AGENTS
            .iter()
            .any(|a| matches!(a.agent_type, AgentType::CopilotCli));
        assert!(found, "CopilotCli should be in KNOWN_AGENTS");
        let def = KNOWN_AGENTS
            .iter()
            .find(|a| matches!(a.agent_type, AgentType::CopilotCli))
            .unwrap();
        assert_eq!(def.binary, "copilot");
        assert_eq!(def.origin, "US");
    }

    #[test]
    fn copilot_npx_package_in_probe_runtime() {
        let def = KNOWN_AGENTS
            .iter()
            .find(|a| matches!(a.agent_type, AgentType::CopilotCli))
            .unwrap();
        let pkg = match def.agent_type {
            AgentType::CopilotCli => Some("@github/copilot"),
            _ => None,
        };
        assert_eq!(pkg, Some("@github/copilot"));
    }

    // ═══════════════════════════════════════════════════════════════════
    // Cross-agent regression tests (auto-extends when agents are added)
    // ═══════════════════════════════════════════════════════════════════
    //
    // These tests iterate over ALL known agents and verify that each one
    // has a complete configuration. When you add a new AgentType variant
    // or a new KNOWN_AGENTS entry, these tests fail if you forget any
    // of the supporting pieces (runner config, DB serialization, etc.).

    /// All non-Custom AgentType variants must have a KNOWN_AGENTS entry.
    #[test]
    fn cross_agent_every_type_in_known_agents() {
        let all_types = [
            AgentType::ClaudeCode,
            AgentType::Codex,
            AgentType::OpenCode,
            AgentType::Vibe,
            AgentType::GeminiCli,
            AgentType::Kiro,
            AgentType::CopilotCli,
            AgentType::Ollama,
            AgentType::LiteLlm,
            AgentType::Nvidia,
        ];
        for agent_type in &all_types {
            let found = KNOWN_AGENTS.iter().any(|a| {
                std::mem::discriminant(&a.agent_type) == std::mem::discriminant(agent_type)
            });
            assert!(
                found,
                "AgentType::{:?} is missing from KNOWN_AGENTS — add an AgentDef entry",
                agent_type
            );
        }
        // Reverse: every KNOWN_AGENTS entry must map to a real AgentType
        assert_eq!(
            KNOWN_AGENTS.len(),
            all_types.len(),
            "KNOWN_AGENTS has {} entries but we expect {} (one per non-Custom AgentType)",
            KNOWN_AGENTS.len(),
            all_types.len()
        );
    }

    /// Every LOCAL KNOWN_AGENTS entry must have a non-empty binary name and
    /// install command. A remote provider (KT-337) legitimately has neither: it
    /// is reached over HTTP with a key, so demanding a binary would force a
    /// fictitious one and make detection report it as permanently missing.
    #[test]
    fn cross_agent_definitions_are_complete() {
        for def in KNOWN_AGENTS {
            if is_remote_provider(def) {
                assert!(
                    def.install_cmd.is_empty(),
                    "{:?} is remote (no binary) but carries an install_cmd",
                    def.agent_type
                );
                continue;
            }
            assert!(
                !def.binary.is_empty(),
                "{:?} has empty binary name",
                def.agent_type
            );
            assert!(
                !def.install_cmd.is_empty(),
                "{:?} has empty install_cmd",
                def.agent_type
            );
            assert!(
                !def.name.is_empty(),
                "{:?} has empty display name",
                def.agent_type
            );
            assert!(
                !def.origin.is_empty(),
                "{:?} has empty origin",
                def.agent_type
            );
        }
    }

    /// Each OS must receive an installer it can execute.
    #[test]
    fn the_ollama_install_command_fits_the_host_os() {
        let def = KNOWN_AGENTS
            .iter()
            .find(|d| matches!(d.agent_type, AgentType::Ollama))
            .expect("Ollama is a known agent");

        #[cfg(target_os = "macos")]
        assert!(
            def.install_cmd.starts_with("brew "),
            "macOS installs Ollama with Homebrew, not `{}`",
            def.install_cmd
        );
        #[cfg(target_os = "windows")]
        assert!(
            def.install_cmd.starts_with("winget "),
            "Windows installs Ollama with winget, not `{}`",
            def.install_cmd
        );
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        assert!(
            def.install_cmd.contains("ollama.com/install.sh"),
            "Linux installs Ollama with the vendor script, not `{}`",
            def.install_cmd
        );
    }

    /// Every agent in KNOWN_AGENTS must NOT be the Custom variant.
    /// runner.rs has exhaustive match on AgentType — the compiler enforces
    /// that every variant has a command builder. This test documents that
    /// KNOWN_AGENTS only contains real agents.
    #[test]
    fn cross_agent_no_custom_in_known_agents() {
        for def in KNOWN_AGENTS {
            assert!(
                !matches!(def.agent_type, AgentType::Custom),
                "KNOWN_AGENTS must not contain Custom — it has no CLI binary"
            );
        }
    }

    /// The macOS binary skip list must include ALL npm-based agents.
    /// If you add a new npm agent, it needs to be in the skip list
    /// (otherwise macOS Docker users get a Darwin binary that can't execute).
    #[test]
    fn cross_agent_macos_skip_covers_npm_agents() {
        // ENFORCES (no longer just documents) that every npm-installed agent
        // is present in the macOS skip list. If this test fails after adding
        // a new npm agent, update BOTH `MACOS_HOST_BIN_SKIP` and
        // `backend/entrypoint.sh`.
        let npm_agents: Vec<&str> = KNOWN_AGENTS
            .iter()
            .filter(|d| d.install_cmd.starts_with("npm "))
            .map(|d| d.binary)
            .collect();

        assert!(npm_agents.len() >= 4,
            "Expected at least 4 npm agents, found {}. If you added one, extend MACOS_HOST_BIN_SKIP + entrypoint.sh.",
            npm_agents.len());

        for binary in &npm_agents {
            assert!(
                MACOS_HOST_BIN_SKIP.contains(binary),
                "macOS skip list MUST include '{}' — without it, macOS users \
                 get the Darwin binary from the host mount which can't execute \
                 in the Linux container. Add it to MACOS_HOST_BIN_SKIP in \
                 agents/mod.rs AND to backend/entrypoint.sh.",
                binary,
            );
        }
    }

    /// Regression guard for the gemini + copilot bug reported 2026-04-15:
    /// macOS users couldn't see Gemini detected because `gemini` was missing
    /// from the skip list despite being npm-installed.
    #[test]
    fn macos_skip_list_includes_gemini_and_copilot() {
        assert!(
            MACOS_HOST_BIN_SKIP.contains(&"gemini"),
            "regression: gemini dropped from macOS skip list"
        );
        assert!(
            MACOS_HOST_BIN_SKIP.contains(&"copilot"),
            "regression: copilot dropped from macOS skip list"
        );
    }

    /// The Darwin-host skip decision must fire for a host-managed skip-listed
    /// binary on a macOS host. Regression for the "claude → Exec format error"
    /// bug: a Darwin `claude` reachable via the container PATH (host mount)
    /// was returned by `which::which` because the skip was only checked in the
    /// fallback dir-scan, never on the primary PATH resolution.
    #[test]
    fn should_skip_darwin_host_binary_fires_on_macos_host_managed() {
        assert!(
            should_skip_darwin_host_binary("claude", true, true, true),
            "host-managed claude on a macOS host must be skipped"
        );
    }

    /// Must NOT skip when the binary is not host-managed: a Linux `claude`
    /// installed by entrypoint.sh into the container (e.g. ~/.local/bin) is
    /// runnable and must be returned even on a macOS host.
    #[test]
    fn should_skip_darwin_host_binary_keeps_container_linux_copy() {
        assert!(
            !should_skip_darwin_host_binary("claude", false, true, true),
            "a non-host-managed (in-container Linux) claude must be kept"
        );
    }

    /// Must NOT skip on a non-macOS host: a host-mounted binary on Linux/WSL is
    /// a Linux binary and runs fine in the container.
    #[test]
    fn should_skip_darwin_host_binary_inert_off_macos() {
        assert!(
            !should_skip_darwin_host_binary("claude", true, false, true),
            "host-managed claude on a non-macOS host must NOT be skipped"
        );
    }

    /// Must NOT skip a binary that isn't in the skip list, even on macOS.
    #[test]
    fn should_skip_darwin_host_binary_only_for_listed_names() {
        assert!(
            !should_skip_darwin_host_binary("ollama", true, true, true),
            "ollama is not in MACOS_HOST_BIN_SKIP and must not be skipped"
        );
        // Every listed agent is covered when host-managed on macOS.
        for name in MACOS_HOST_BIN_SKIP {
            assert!(
                should_skip_darwin_host_binary(name, true, true, true),
                "{} is in the skip list but was not skipped",
                name
            );
        }
    }

    #[test]
    fn native_permission_is_independent_of_installation_and_the_general_switch() {
        let mut config = crate::core::config::default_config();
        let mut agents = [
            detection(AgentType::CopilotCli, true),
            detection(AgentType::Codex, true),
        ];
        for disabled in [false, true] {
            config.disabled_agents = if disabled {
                vec![AgentType::CopilotCli]
            } else {
                vec![]
            };
            for allowed in [false, true] {
                config.agents.copilot_cli.native_enabled = allowed;
                apply_configured_status(&mut agents, &config);
                assert!(agents[0].installed);
                assert_eq!(agents[0].enabled, !disabled);
                assert_eq!(agents[0].native_enabled, Some(allowed));
                assert_eq!(agents[1].native_enabled, None);
            }
        }
        config.agents.copilot_cli.native_enabled = false;
        config.agents.copilot_cli.full_access = true;
        apply_configured_status(&mut agents, &config);
        assert_eq!(agents[0].native_enabled, Some(true));
    }

    #[test]
    fn gemini_preflight_rejects_missing_auth() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        std::fs::write(&settings, r#"{"mcpServers":{}}"#).unwrap();
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &GeminiAuthSignals::default()),
            Some(false)
        );
    }

    #[test]
    fn gemini_preflight_accepts_cached_oauth_without_reading_credentials() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        std::fs::write(
            &settings,
            r#"{"security":{"auth":{"selectedType":"oauth-personal"}}}"#,
        )
        .unwrap();
        assert_eq!(
            gemini_config_and_auth_ready(&settings, true, &GeminiAuthSignals::default()),
            Some(true)
        );
    }

    #[test]
    fn gemini_preflight_rejects_any_unknown_mcp_key_even_with_auth() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        std::fs::write(
            &settings,
            r#"{"mcpServers":{"bad":{"command":"x","futureUnknown":true}}}"#,
        )
        .unwrap();
        let signals = GeminiAuthSignals {
            gemini_api_key: true,
            ..GeminiAuthSignals::default()
        };
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &signals),
            Some(false)
        );
    }

    #[test]
    fn gemini_preflight_rejects_wrong_mcp_field_type() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        std::fs::write(&settings, r#"{"mcpServers":{"bad":{"command":["x"]}}}"#).unwrap();
        let signals = GeminiAuthSignals {
            gemini_api_key: true,
            ..GeminiAuthSignals::default()
        };
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &signals),
            Some(false)
        );
    }

    #[test]
    fn gemini_preflight_accepts_current_remote_mcp_fields() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        std::fs::write(
            &settings,
            r#"{"mcpServers":{"remote":{"type":"http","httpUrl":"https://example.test/mcp","description":"Remote tools","targetServiceAccount":"worker@example.test","authProviderType":"service_account_impersonation","extension":{"enabled":true,"retries":2,"label":"prod"}},"events":{"type":"sse","url":"https://example.test/events","authProviderType":"dynamic_discovery"},"local":{"type":"stdio","command":"example","authProviderType":"google_credentials"}}}"#,
        )
        .unwrap();
        let signals = GeminiAuthSignals {
            gemini_api_key: true,
            ..GeminiAuthSignals::default()
        };
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &signals),
            Some(true)
        );
    }

    #[test]
    fn gemini_preflight_rejects_invalid_mcp_transport_type() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        std::fs::write(
            &settings,
            r#"{"mcpServers":{"bad":{"type":"websocket","url":"https://example.test"}}}"#,
        )
        .unwrap();
        let signals = GeminiAuthSignals {
            gemini_api_key: true,
            ..GeminiAuthSignals::default()
        };
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &signals),
            Some(false)
        );
    }

    #[test]
    fn gemini_preflight_rejects_extension_name_and_invalid_auth_provider_type() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        let signals = GeminiAuthSignals {
            gemini_api_key: true,
            ..GeminiAuthSignals::default()
        };

        std::fs::write(
            &settings,
            r#"{"mcpServers":{"bad":{"command":"x","extensionName":"legacy"}}}"#,
        )
        .unwrap();
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &signals),
            Some(false)
        );

        std::fs::write(
            &settings,
            r#"{"mcpServers":{"bad":{"command":"x","authProviderType":"custom"}}}"#,
        )
        .unwrap();
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &signals),
            Some(false)
        );
    }

    #[test]
    fn gemini_vertex_requires_routing_and_credential_metadata() {
        let temp = tempfile::tempdir().unwrap();
        let settings = temp.path().join("settings.json");
        std::fs::write(
            &settings,
            r#"{"security":{"auth":{"selectedType":"vertex-ai"}}}"#,
        )
        .unwrap();

        let api_key_only = GeminiAuthSignals {
            google_api_key: true,
            ..GeminiAuthSignals::default()
        };
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &api_key_only),
            Some(false)
        );

        let routing_only = GeminiAuthSignals {
            google_cloud_project: true,
            google_cloud_location: true,
            ..GeminiAuthSignals::default()
        };
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &routing_only),
            Some(false)
        );

        let api_key_with_routing = GeminiAuthSignals {
            google_api_key: true,
            google_cloud_project: true,
            google_cloud_location: true,
            ..GeminiAuthSignals::default()
        };
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &api_key_with_routing),
            Some(true)
        );

        let adc_with_routing = GeminiAuthSignals {
            application_default_credentials: true,
            google_cloud_project: true,
            google_cloud_location: true,
            ..GeminiAuthSignals::default()
        };
        assert_eq!(
            gemini_config_and_auth_ready(&settings, false, &adc_with_routing),
            Some(true)
        );
    }

    #[test]
    fn gemini_auth_signals_require_existing_application_credentials_path() {
        let temp = tempfile::tempdir().unwrap();
        let present = temp.path().join("adc.json");
        std::fs::write(&present, "{}").unwrap();
        let missing = temp.path().join("missing.json");

        assert!(application_default_credentials_exist(
            Some(present.into_os_string()),
            None
        ));
        assert!(!application_default_credentials_exist(
            Some(missing.into_os_string()),
            None
        ));
        assert!(!application_default_credentials_exist(None, None));
    }

    #[test]
    fn gemini_explicit_missing_adc_does_not_fall_back_to_home() {
        let temp = tempfile::tempdir().unwrap();
        let gcloud = temp.path().join(".config/gcloud");
        std::fs::create_dir_all(&gcloud).unwrap();
        std::fs::write(gcloud.join("application_default_credentials.json"), "{}").unwrap();

        assert!(!application_default_credentials_exist(
            Some(temp.path().join("missing.json").into_os_string()),
            Some(temp.path().to_path_buf())
        ));
        assert!(application_default_credentials_exist(
            None,
            Some(temp.path().to_path_buf())
        ));
    }
}
