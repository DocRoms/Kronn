// Prevents additional console window on Windows in release
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    io::{Read, Write},
    sync::Arc,
};
use tokio::sync::RwLock;

use kronn::{
    AppState, DEFAULT_MAX_CONCURRENT_AGENTS, build_router,
    core::{config, mcp_scanner},
    db::Database,
    models::{ApiKey, AppConfig},
    workflows::WorkflowEngine,
};

// Embed frontend/dist/ into the binary at compile time.
// This ensures the desktop app works regardless of install location.
use include_dir::{Dir, include_dir};
mod port;
mod tray_labels;
static FRONTEND_DIST: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../../frontend/dist");
const BACKEND_STARTUP_ATTEMPTS: usize = 600;
const BACKEND_STARTUP_POLL: std::time::Duration = std::time::Duration::from_millis(100);

// ── Wake lock ──────────────────────────────────────────────────────────────

#[cfg(target_os = "macos")] // Share the backend's descriptor-safe caffeinate process.
mod wake_lock {
    use kronn::core::power_guard::{self, PowerLease};
    use std::sync::{Mutex, MutexGuard};

    // Only the cron watcher owns this lease. A run can hold another one
    // without making the watcher think it already acquired its own.
    fn cron_lease() -> MutexGuard<'static, Option<PowerLease>> {
        static LEASE: Mutex<Option<PowerLease>> = Mutex::new(None);
        LEASE
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn is_active() -> bool {
        cron_lease().is_some()
    }

    pub fn acquire() {
        cron_lease().get_or_insert_with(|| {
            tracing::info!("Acquiring the cron wake lock");
            power_guard::acquire()
        });
    }

    pub fn release() {
        if cron_lease().take().is_some() {
            tracing::info!("Released the cron wake lock");
        }
    }
}

#[cfg(not(target_os = "macos"))] // Windows uses SetThreadExecutionState, other platforms only track state.
mod wake_lock {
    use std::sync::atomic::{AtomicBool, Ordering};

    static ACTIVE: AtomicBool = AtomicBool::new(false);

    pub fn is_active() -> bool {
        ACTIVE.load(Ordering::Relaxed)
    }

    /// Acquire a wake lock — prevents the OS from sleeping.
    pub fn acquire() {
        if ACTIVE.swap(true, Ordering::SeqCst) {
            return; // Already active
        }
        tracing::info!("Wake lock acquired — preventing system sleep");
        #[cfg(target_os = "windows")]
        unsafe {
            // ES_CONTINUOUS | ES_SYSTEM_REQUIRED — prevent sleep, allow screen off
            windows_set_execution_state(0x80000001 | 0x00000001);
        }
        // Linux: systemd-inhibit or similar — most Linux desktops don't auto-sleep
    }

    /// Release the wake lock — allow the OS to sleep again.
    pub fn release() {
        if !ACTIVE.swap(false, Ordering::SeqCst) {
            return; // Already released
        }
        tracing::info!("Wake lock released — system can sleep");
        #[cfg(target_os = "windows")]
        unsafe {
            // ES_CONTINUOUS only — restore normal sleep behavior
            windows_set_execution_state(0x80000001);
        }
    }

    #[cfg(target_os = "windows")]
    unsafe fn windows_set_execution_state(flags: u32) {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetThreadExecutionState(esFlags: u32) -> u32;
        }
        // SAFETY: the flags go by value; the call has no memory precondition.
        unsafe {
            SetThreadExecutionState(flags);
        }
    }
}

#[cfg(test)]
mod wake_lock_tests {
    use super::wake_lock::*;

    static TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn test_guard() -> std::sync::MutexGuard<'static, ()> {
        TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn acquire_sets_active() {
        let _guard = test_guard();
        assert!(!is_active());
        acquire();
        assert!(is_active());
        release();
    }

    #[test]
    fn release_clears_active() {
        let _guard = test_guard();
        acquire();
        release();
        assert!(!is_active());
    }

    #[test]
    fn double_acquire_is_idempotent() {
        let _guard = test_guard();
        acquire();
        acquire(); // Should not panic or double-lock
        assert!(is_active());
        release();
        assert!(!is_active());
    }

    #[test]
    fn double_release_is_idempotent() {
        let _guard = test_guard();
        acquire();
        release();
        release(); // Should not panic
        assert!(!is_active());
    }

    #[cfg(target_os = "macos")] // caffeinate is the macOS sleep inhibitor.
    #[test]
    fn cron_and_runs_share_a_pipe_safe_helper() {
        use kronn::core::{child_env, cmd::sync_tool_cmd, power_guard};
        use nix::errno::Errno;
        use nix::fcntl::{FcntlArg, OFlag, fcntl};
        use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
        use nix::unistd::{Pid, pipe, read};
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::time::{Duration, Instant};

        // Confine the inheritable pipe and PATH to one test in a fresh process.
        // A stand-in avoids requiring a live macOS power service on the runner.
        const PROBE: &str = "KRONN_TEST_CRON_POWER_PROBE";
        let Ok(dir) = child_env::var(PROBE) else {
            let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
            fs::create_dir(&dir).unwrap();
            let helper = dir.join("caffeinate");
            fs::write(
                &helper,
                "#!/bin/sh\nexec >/dev/null 2>&1\necho $$ >> \"$0.pids\"\nexec /bin/sleep 15\n",
            )
            .unwrap();
            fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
            let output = sync_tool_cmd(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "wake_lock_tests::cron_and_runs_share_a_pipe_safe_helper",
                    "--nocapture",
                ])
                .env(PROBE, &dir)
                .env("PATH", &dir)
                .output()
                .unwrap();
            fs::remove_dir_all(dir).unwrap();
            assert!(output.status.success(), "{output:?}");
            assert!(String::from_utf8_lossy(&output.stdout).contains("probe complete"));
            return;
        };

        // Reproduce the interval between pipe() and setting FD_CLOEXEC.
        // A leaked writer gives EAGAIN immediately instead of hanging the suite.
        let (reader, writer) = pipe().unwrap();
        fcntl(&reader, FcntlArg::F_SETFL(OFlag::O_NONBLOCK)).unwrap();
        acquire();
        let path = std::path::Path::new(&dir).join("caffeinate.pids");
        let deadline = Instant::now() + Duration::from_secs(5);
        let pid = loop {
            if let Ok(pids) = fs::read_to_string(&path)
                && pids.ends_with('\n')
            {
                break Pid::from_raw(pids.trim().parse().unwrap());
            }
            assert!(Instant::now() < deadline, "helper did not start");
            std::thread::yield_now();
        };
        drop(writer);
        assert_eq!(read(&reader, &mut [0]), Ok(0), "helper kept the pipe open");
        let run = power_guard::acquire();
        release();
        assert!(!is_active(), "the run owns its own lease");
        let nonblocking = Some(WaitPidFlag::WNOHANG);
        assert_eq!(waitpid(pid, nonblocking), Ok(WaitStatus::StillAlive));
        drop(run);
        assert_eq!(waitpid(None, nonblocking), Err(Errno::ECHILD));
        assert_eq!(fs::read_to_string(path).unwrap(), format!("{pid}\n"));
        println!("probe complete");
    }
}

// ── Wake lock watcher ──────────────────────────────────────────────────────

/// Periodically check if any cron workflows are enabled and toggle the wake lock.
async fn wake_lock_watcher(db: Arc<Database>) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
    loop {
        interval.tick().await;
        let has_cron = db
            .with_conn(|conn| {
                let count: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM workflows WHERE enabled = 1 AND json_extract(trigger_json, '$.type') = 'Cron'",
                        [],
                        |row| row.get(0),
                    )
                    .unwrap_or(0);
                Ok(count > 0)
            })
            .await
            .unwrap_or(false);

        if has_cron && !wake_lock::is_active() {
            wake_lock::acquire();
        } else if !has_cron && wake_lock::is_active() {
            wake_lock::release();
        }
    }
}

// ── Helpers ────────────────────────────────────────────────────────────────

/// Confirm that the embedded loopback listener answers Kronn's health contract
/// before the packaged webview navigates away from its loading screen. The
/// `instance` tag must be this launch's: another Kronn on the port is refused.
fn probe_kronn_backend(port: u16, expected_instance: &str) -> Option<String> {
    let address = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) =
        std::net::TcpStream::connect_timeout(&address, std::time::Duration::from_millis(400))
    else {
        return None;
    };
    let timeout = Some(std::time::Duration::from_millis(800));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    if stream
        .write_all(b"GET /api/health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return None;
    }
    let mut response = String::new();
    if stream.read_to_string(&mut response).is_err() {
        return None;
    }
    if !response.starts_with("HTTP/1.1 200") {
        return None;
    }
    let body = response.split("\r\n\r\n").nth(1)?;
    let health: serde_json::Value = serde_json::from_str(body).ok()?;
    if health["instance"].as_str() != Some(expected_instance) {
        return None;
    }
    health["ok"]
        .as_bool()
        .filter(|ok| *ok)
        .and_then(|_| health["version"].as_str().map(str::to_owned))
}

/// Extract embedded frontend files to a temp directory for serving.
/// Returns the path to the extracted directory.
fn extract_frontend_dist() -> std::path::PathBuf {
    // In dev mode, try the filesystem path first (faster iteration, no re-extract)
    #[cfg(debug_assertions)]
    {
        let dev_path =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../frontend/dist");
        if dev_path.join("index.html").exists() {
            tracing::info!("Dev mode: serving frontend from filesystem {:?}", dev_path);
            return dev_path;
        }
    }

    // Production: extract embedded files to a temp directory
    let temp_dir = std::env::temp_dir().join("kronn-desktop-frontend");
    let _ = std::fs::remove_dir_all(&temp_dir); // Clean stale files
    extract_dir(&FRONTEND_DIST, &temp_dir);
    tracing::info!("Extracted frontend dist to {:?}", temp_dir);
    temp_dir
}

/// Recursively extract an embedded directory to the filesystem.
/// `root_target` is always the top-level extraction directory — file.path()
/// returns paths relative to the include_dir root (e.g. "assets/index.js"),
/// so we always join with root_target to avoid doubled paths.
fn extract_dir(dir: &Dir<'_>, root_target: &std::path::Path) {
    for file in dir.files() {
        let path = root_target.join(file.path());
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
        std::fs::write(&path, file.contents()).ok();
    }
    for sub in dir.dirs() {
        extract_dir(sub, root_target);
    }
}

/// Location produced by `backend/sidecars/docs/build_bundle.py` after Tauri
/// copies it under the platform-specific resource directory.
fn bundled_docs_sidecar_path(resource_dir: &std::path::Path) -> std::path::PathBuf {
    resource_dir
        .join("sidecars")
        .join("docs")
        .join("kronn-docs")
        .join(if cfg!(windows) {
            "kronn-docs.exe"
        } else {
            "kronn-docs"
        })
}

fn bundled_mcp_sidecar_path(resource_dir: &std::path::Path) -> std::path::PathBuf {
    resource_dir
        .join("sidecars")
        .join("mcp")
        .join("kronn-mcp")
        .join(if cfg!(windows) {
            "kronn-mcp.exe"
        } else {
            "kronn-mcp"
        })
}

// ── PATH enrichment for desktop apps ───────────────────────────────────────

/// Maximum time we wait for the user's login shell to print its PATH.
/// 5 seconds is enough for normal zsh/bash startups but kills shells that
/// hang on plugin downloads, broken `compinit`, or interactive prompts.
#[cfg(unix)]
const SHELL_PATH_TIMEOUT_SECS: u64 = 5;

/// Messages emitted before the tracing subscriber exists, logged once it does.
type StartupLog = Vec<(tracing::Level, String)>;

/// Log what [`enrich_path`] collected before tracing started.
fn log_startup(messages: StartupLog) {
    for (level, message) in messages {
        match level {
            tracing::Level::ERROR => tracing::error!("{message}"),
            tracing::Level::WARN => tracing::warn!("{message}"),
            tracing::Level::INFO => tracing::info!("{message}"),
            _ => tracing::debug!("{message}"),
        }
    }
}

/// Try to load the user's actual shell PATH by running their login shell.
/// On macOS GUI apps, the inherited PATH is minimal (/usr/bin:/bin:...).
/// Apps like VS Code use this technique to get the same PATH as Terminal.app.
///
/// Hardened against:
/// - SHELL not set / pointing to /bin/false / non-existent shell
/// - Slow/hanging .zshrc, .bashrc (timeout + kill)
/// - Shells that fail with -i -l (e.g. fish strict mode) — stderr is logged
/// - Empty SHELL var
#[cfg(unix)]
fn shell_path_from_user_shell(log: &mut StartupLog) -> Option<String> {
    let shell = kronn::core::child_env::var("SHELL")
        .ok()
        .filter(|s| !s.is_empty() && s != "/bin/false" && std::path::Path::new(s).exists())
        .unwrap_or_else(|| "/bin/bash".to_string());

    // Spawn the shell as a child process so we can enforce a timeout.
    // -i = interactive (sources .zshrc/.bashrc), -l = login (sources .profile)
    // The rc files run with the base allow-list (HOME, PATH, SHELL…), never
    // the desktop's whole environment (KT-1006).
    let mut child = match kronn::core::cmd::sync_tool_cmd(&shell)
        .args(["-i", "-l", "-c", "echo $PATH"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            log.push((
                tracing::Level::WARN,
                format!("Cannot spawn shell {shell} for PATH discovery: {e}"),
            ));
            return None;
        }
    };

    let deadline =
        std::time::Instant::now() + std::time::Duration::from_secs(SHELL_PATH_TIMEOUT_SECS);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                let output = match child.wait_with_output() {
                    Ok(o) => o,
                    Err(e) => {
                        log.push((
                            tracing::Level::WARN,
                            format!("Failed to read shell output: {e}"),
                        ));
                        return None;
                    }
                };
                if !status.success() {
                    let stderr = String::from_utf8_lossy(&output.stderr);
                    log.push((
                        tracing::Level::DEBUG,
                        format!(
                            "Shell {shell} exited with {status} when probing PATH; stderr: {}",
                            stderr.trim()
                        ),
                    ));
                    return None;
                }
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                return if path.is_empty() { None } else { Some(path) };
            }
            Ok(None) => {
                if std::time::Instant::now() >= deadline {
                    log.push((
                        tracing::Level::WARN,
                        format!(
                            "Shell {shell} did not return PATH within {SHELL_PATH_TIMEOUT_SECS}s — killing and falling back to defaults"
                        ),
                    ));
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(e) => {
                log.push((
                    tracing::Level::WARN,
                    format!("Failed to poll shell child: {e}"),
                ));
                let _ = child.kill();
                return None;
            }
        }
    }
}

#[cfg(not(unix))]
fn shell_path_from_user_shell(_log: &mut StartupLog) -> Option<String> {
    None
}

/// Discover all `bin/` directories under a node-version-manager root like
/// `~/.nvm/versions/node` or `~/.fnm/node-versions`.
fn discover_versioned_bins(root: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(root) {
        for entry in entries.flatten().take(64) {
            // hard cap to avoid pathological PATH bloat with hundreds of versions
            // common bin layout: <root>/<version>/bin
            let direct = entry.path().join("bin");
            if direct.is_dir() {
                out.push(direct.to_string_lossy().to_string());
                continue;
            }
            // fnm layout: <root>/<version>/installation/bin
            let fnm = entry.path().join("installation").join("bin");
            if fnm.is_dir() {
                out.push(fnm.to_string_lossy().to_string());
            }
        }
    }
    out
}

/// GUI apps on macOS inherit a minimal PATH (/usr/bin:/bin:/usr/sbin:/sbin).
/// Shell-installed tools (npm global, homebrew, cargo, pip, etc.) are invisible.
/// This loads the user's actual shell PATH AND adds common installation directories.
/// It writes the live environment, so it runs in `main` before any thread;
/// it returns its messages for the log, which starts later.
fn enrich_path() -> StartupLog {
    let mut log = StartupLog::new();
    // Step 0: ensure HOME is set BEFORE we start building paths from $HOME.
    // Some Tauri macOS launches strip HOME — recover it from $USER if missing.
    #[cfg(unix)]
    if kronn::core::child_env::var("HOME").is_err()
        && let Ok(user) = kronn::core::child_env::var("USER")
    {
        #[cfg(target_os = "macos")]
        let home_guess = format!("/Users/{}", user);
        #[cfg(not(target_os = "macos"))]
        let home_guess = format!("/home/{}", user);
        if std::path::Path::new(&home_guess).is_dir() {
            kronn::core::child_env::set_var("HOME", &home_guess);
            log.push((
                tracing::Level::WARN,
                format!("HOME was not set, recovered to {home_guess}"),
            ));
        }
    }

    #[cfg(target_os = "windows")]
    let separator = ";";
    #[cfg(not(target_os = "windows"))]
    let separator = ":";

    let current_path = kronn::core::child_env::var("PATH").unwrap_or_default();
    let mut paths: Vec<String> = current_path.split(separator).map(String::from).collect();

    // Step 1: try to load the full PATH from the user's shell (Unix only).
    // Has its own timeout so it never blocks startup more than a few seconds.
    if let Some(shell_path) = shell_path_from_user_shell(&mut log) {
        for dir in shell_path.split(separator) {
            let dir = dir.to_string();
            if !dir.is_empty() && !paths.contains(&dir) {
                paths.push(dir);
            }
        }
        log.push((tracing::Level::INFO, "Loaded PATH from user shell".into()));
    }

    // Step 2: add common install dirs as fallback (in case shell loading failed
    // or some dirs aren't in the shell PATH).
    let mut extra_dirs: Vec<String> = Vec::new();

    #[cfg(unix)]
    {
        let home = kronn::core::child_env::var("HOME").unwrap_or_else(|_| "/root".to_string());
        extra_dirs.extend([
            // npm global (macOS/Linux)
            format!("{}/.local/bin", home),
            format!("{}/.npm-global/bin", home),
            format!("{}/.npm/bin", home),
            // Homebrew (macOS Apple Silicon + Intel)
            "/opt/homebrew/bin".to_string(),
            "/opt/homebrew/sbin".to_string(),
            "/opt/homebrew/opt/node/bin".to_string(),
            "/usr/local/bin".to_string(),
            "/usr/local/sbin".to_string(),
            // Cargo (Rust)
            format!("{}/.cargo/bin", home),
            // Python / pip / pyenv
            format!("{}/Library/Python/3.11/bin", home),
            format!("{}/Library/Python/3.12/bin", home),
            format!("{}/Library/Python/3.13/bin", home),
            format!("{}/.local/share/pipx/venvs/bin", home),
            format!("{}/.pyenv/shims", home),
            format!("{}/.pyenv/bin", home),
            // uv (Python)
            format!("{}/.local/share/uv/bin", home),
            // Node version managers — symlinks first, dynamic discovery below
            format!("{}/.nvm/current/bin", home),
            format!("{}/.fnm/current/bin", home),
            format!("{}/.volta/bin", home),
            format!("{}/.asdf/shims", home),
            format!("{}/.asdf/bin", home),
            // Bun
            format!("{}/.bun/bin", home),
            // Linux package managers
            "/snap/bin".to_string(),
            format!("{}/.local/share/flatpak/exports/bin", home),
            format!("{}/.nix-profile/bin", home),
            "/run/current-system/sw/bin".to_string(),
        ]);

        // Dynamic discovery for nvm/fnm version dirs (real install paths,
        // not just the `current` symlink which can be broken).
        extra_dirs.extend(discover_versioned_bins(&format!(
            "{}/.nvm/versions/node",
            home
        )));
        extra_dirs.extend(discover_versioned_bins(&format!(
            "{}/.fnm/node-versions",
            home
        )));
    }

    #[cfg(target_os = "windows")]
    {
        // Windows GUI apps also inherit a minimal PATH. Add the standard
        // npm-global, cargo, python, scoop, chocolatey locations.
        if let Ok(userprofile) = kronn::core::child_env::var("USERPROFILE") {
            extra_dirs.extend([
                format!("{}\\AppData\\Roaming\\npm", userprofile),
                format!("{}\\AppData\\Local\\npm", userprofile),
                format!("{}\\.cargo\\bin", userprofile),
                format!("{}\\.local\\bin", userprofile),
                format!(
                    "{}\\AppData\\Local\\Programs\\Python\\Python311\\Scripts",
                    userprofile
                ),
                format!(
                    "{}\\AppData\\Local\\Programs\\Python\\Python312\\Scripts",
                    userprofile
                ),
                format!(
                    "{}\\AppData\\Local\\Programs\\Python\\Python313\\Scripts",
                    userprofile
                ),
                format!("{}\\AppData\\Local\\Microsoft\\WinGet\\Links", userprofile),
                format!("{}\\scoop\\shims", userprofile),
                format!("{}\\.bun\\bin", userprofile),
                format!("{}\\.volta\\bin", userprofile),
            ]);
        }
        if let Ok(programdata) = kronn::core::child_env::var("ProgramData") {
            extra_dirs.push(format!("{}\\chocolatey\\bin", programdata));
        }
        extra_dirs.push("C:\\Program Files\\nodejs".to_string());
        extra_dirs.push("C:\\Program Files\\Git\\cmd".to_string());
    }

    let mut added = 0;
    for dir in &extra_dirs {
        if !paths.contains(dir) && std::path::Path::new(dir).is_dir() {
            paths.push(dir.clone());
            added += 1;
        }
    }

    let new_path = paths.join(separator);
    kronn::core::child_env::set_var("PATH", &new_path);
    log.push((
        tracing::Level::INFO,
        format!(
            "PATH enriched: {} fallback dirs added, total {} entries",
            added,
            paths.len()
        ),
    ));
    log
}

// ── Backend ────────────────────────────────────────────────────────────────

fn desktop_app_state(
    config: Arc<RwLock<AppConfig>>,
    database: Arc<Database>,
    max_agents: usize,
    data_dir_lock: std::fs::File,
) -> AppState {
    AppState::new_defaults(config, database, max_agents).with_data_dir_lock(data_dir_lock)
}

fn configure_embedded_server(server: &mut kronn::models::ServerConfig, port: u16) {
    if !kronn::core::net_expose::is_exposed_host(&server.host) {
        server.host = "127.0.0.1".to_string();
    }
    server.runtime_port = Some(port);
}

/// What the embedded server binds (KT-1596): the shared boot plan for a native
/// runtime, fed by the configured host and the proxy declaration. Never Docker:
/// the desktop app owns its listening interface.
fn embedded_boot_bind(server: &kronn::models::ServerConfig) -> kronn::core::net_expose::BootBind {
    kronn::core::net_expose::boot_bind(
        &server.host,
        false,
        None,
        false,
        kronn::core::net_expose::proxy_declared_for(server),
    )
}

/// The LAN guard on what the embedded server can be reached through: the same
/// predicate as the bind itself, so `::` is as exposed as `0.0.0.0`, and a
/// declared proxy counts even though the server then binds loopback.
fn embedded_lan_guard(
    boot_bind: &kronn::core::net_expose::BootBind,
    auth_enabled: bool,
    token_configured: bool,
    ack_insecure: bool,
) -> Option<String> {
    kronn::core::net_expose::insecure_lan_boot_error(
        boot_bind.reachable_from_network,
        auth_enabled,
        token_configured,
        ack_insecure,
    )
}

/// Start the Kronn backend server on the port reserved by `reserved`
/// (runs in a tokio task).
async fn start_backend(
    port: u16,
    reserved: std::net::TcpListener,
    dist_dir: std::path::PathBuf,
    data_dir_lock: std::fs::File,
    env_token: Option<String>,
) -> anyhow::Result<()> {
    tracing::info!("Starting embedded Kronn backend on port {}", port);

    // Every child belongs to this embedded instance, including when a shell
    // inherited an override for a separate Docker/standalone installation.
    // Threads run already: the overlay, never the live environment.
    kronn::core::child_env::set_overlay_var(
        "KRONN_BACKEND_URL",
        format!("http://127.0.0.1:{port}"),
    );

    // Load or create config; also arms the process timezone and anti-hallucination mode.
    let mut app_config = kronn::load_startup_config().await?;

    // Embedded mode: bind loopback by default, but HONOR the network-exposure
    // toggle (`config.server.host = 0.0.0.0`) so the desktop app can join the
    // contacts / P2P mesh. The webview always talks to 127.0.0.1:port (which
    // 0.0.0.0 includes), so the local UI is unaffected either way. We never bind
    // an arbitrary configured host in embedded mode — only loopback or bind-all.
    configure_embedded_server(&mut app_config.server, port);
    // KT-1596 — a requested exposure that nothing encrypts never serves the token
    // in clear: the embedded server falls back to loopback (the webview talks to
    // 127.0.0.1 anyway) and Settings says why, instead of a startup-error screen
    // with no UI to switch the toggle back.
    let boot_bind = embedded_boot_bind(&app_config.server);
    let bind_host = boot_bind.bind_host.clone();

    let max_agents = if app_config.server.max_concurrent_agents > 0 {
        app_config.server.max_concurrent_agents
    } else {
        DEFAULT_MAX_CONCURRENT_AGENTS
    };

    // Open database
    // An error (disk too full for the pre-migration backup, a failed migration)
    // reaches the startup screen instead of panicking the backend thread.
    let database = Arc::new(
        Database::open()
            .map_err(|e| anyhow::anyhow!("Kronn could not open its database: {e:#}"))?,
    );

    // Resolve the encryption key and the stored credentials now the DB is open.
    kronn::resolve_key_and_credentials(&mut app_config, &database, env_token).await?;
    // Before any request resolves a project's AI doc folder (KT-263).
    kronn::arm_docs_locations(&database).await?;
    // KT-1751 fourth review — before the first launch: every project registered
    // and its lane entry published, as the standalone backend does.
    if let Err(e) = kronn::arm_lane_settings(&database, &app_config.workers.lane_warm).await {
        tracing::warn!("project lane settings not loaded: {e:#}");
    }

    // Same LAN guard as the standalone backend: never serve the network with
    // an unauthenticated API.
    let ack_insecure = kronn::core::child_env::var("KRONN_ALLOW_INSECURE_LAN")
        .map(|v| matches!(v.trim(), "1" | "true" | "yes"))
        .unwrap_or(false);
    if let Some(msg) = embedded_lan_guard(
        &boot_bind,
        app_config.server.auth_enabled,
        app_config.server.auth_token_or_lock(),
        ack_insecure,
    ) {
        tracing::error!("{msg}");
        return Err(anyhow::anyhow!(msg));
    }
    if let Some(notice) = boot_bind.notice() {
        tracing::warn!("{notice}");
    }

    // Before any launch: which projects hand their agents a GitHub token (D2).
    match kronn::core::github_connection::load_grants(
        &database,
        app_config.encryption_secret.as_deref(),
    )
    .await
    {
        Ok(n) => tracing::info!("GitHub connections loaded: {n} connected project(s)"),
        Err(e) => tracing::error!("GitHub connections not loaded (no agent gets a token): {e}"),
    }

    match kronn::bootstrap_external_api_connections(&database, &mut app_config).await {
        Ok(true) => {
            if let Err(e) = config::save(&app_config).await {
                tracing::error!("External API runtime configuration reconciliation failed: {e}");
            }
        }
        Ok(false) => {}
        Err(e) => tracing::error!("External API connection backfill failed: {e}"),
    }

    match kronn::bootstrap_access_levels(&database, &app_config).await {
        Ok(0) => {}
        Ok(written) => tracing::info!("Access levels carried from the agent switches: {written}"),
        Err(e) => tracing::error!("Access level migration failed: {e}"),
    }

    // Match standalone boot: project the durable model/effort catalog before
    // workflows or HTTP handlers can launch a runtime.
    if let Err(e) =
        kronn::core::model_catalog::migrate_hardcoded_catalog_once(&database, &app_config).await
    {
        tracing::error!("Model catalog migration failed: {e}");
    }

    // KT-1030: Kronn's default todo board, installed once.
    kronn::core::default_todo::install_on_boot(&database, &app_config.language).await;

    // Build state via the shared factory — any new AppState field gets
    // picked up here automatically (see kronn::AppState::new_defaults).
    let config_arc = Arc::new(RwLock::new(app_config));
    let state = desktop_app_state(config_arc, database.clone(), max_agents, data_dir_lock);

    // Fire up the kronn-docs sidecar in the background — best-effort,
    // skips gracefully if the Python venv isn't set up.
    {
        let sc = state.docs_sidecar.clone();
        tokio::spawn(async move { sc.start().await });
    }

    // Workflow engine gets a clone of the state (same pattern as backend main.rs)
    let workflow_engine = Arc::new(WorkflowEngine::new(state.clone()));

    // Plugins, as the standalone backend: catalogue rows, hashes, the seal of
    // the launches stored before approvals, then every CLI file (KT-2355).
    let secret = state.config.read().await.encryption_secret.clone();
    mcp_scanner::prepare_plugins_in(&state.db, secret).await;

    // ── Boot scans (same as backend main.rs) ───────────────────────────
    // Orphan workflow runs: mark any still-Running rows as Failed.
    let cleaned = state
        .db
        .with_conn(|conn| {
            let runs = conn.execute(
                "UPDATE workflow_runs SET status = 'Failed', finished_at = datetime('now') \
             WHERE status = 'Running'",
                [],
            )?;
            Ok(runs)
        })
        .await;
    if let Ok(n) = cleaned
        && n > 0
    {
        tracing::warn!("Orphan scan: {} runs marked Failed", n);
    }

    // Requeue durable agent jobs interrupted by the previous desktop process.
    match state
        .db
        .with_conn(kronn::db::agent_dispatch::reset_running_after_restart)
        .await
    {
        Ok(count) if count > 0 => {
            tracing::warn!("Agent dispatch recovery: requeued {count} interrupted job(s)")
        }
        Ok(_) => {}
        Err(error) => tracing::warn!("Agent dispatch recovery failed: {error}"),
    }

    // Partial response recovery: convert dangling checkpoints to Agent messages.
    let recovered = state
        .db
        .with_conn(kronn::db::discussions::recover_partial_responses)
        .await;
    if let Ok(ids) = recovered
        && !ids.is_empty()
    {
        tracing::warn!("Partial recovery: {} discussion(s)", ids.len());
        let _ = state
            .ws_broadcast
            .send(kronn::models::WsMessage::PartialResponseRecovered {
                discussion_ids: ids,
            });
    }

    let awaiting = state
        .db
        .with_conn(kronn::db::discussions::reconcile_awaiting_agents)
        .await;
    if let Ok(ids) = awaiting
        && !ids.is_empty()
    {
        tracing::warn!("Awaiting-agent reconcile: {} discussion(s)", ids.len());
        let _ = state
            .ws_broadcast
            .send(kronn::models::WsMessage::AgentRunsInterrupted {
                discussion_ids: ids,
            });
    }

    // KT-2118 — the boot recovery of task workers (the sessions a previous run
    // left, the interrupted executions), as the server's boot does, before the
    // dispatcher can claim a recovered job.
    let orchestration_recovery = kronn::api::orchestration::reconcile_at_boot(&state).await;
    if !orchestration_recovery.errors.is_empty() {
        tracing::warn!(
            errors = ?orchestration_recovery.errors,
            "Task orchestration boot reconciliation reported errors"
        );
    }

    kronn::api::discussions::start_agent_dispatcher(state.clone());
    kronn::api::orchestration::start_resilience_watchdog(state.clone());
    kronn::api::orchestration::spawn_deferred_boot_resumes(
        state.clone(),
        orchestration_recovery.deferred_resumes,
    );

    // Auto-discover API keys (skipped while the credential store is locked:
    // they would go to config.toml in clear).
    if kronn::core::credential_store::refuse_credential_change().is_ok() {
        let discovered = kronn::core::key_discovery::discover_keys().await;
        // Adopted only once saved: a failed save never leaves unsaved keys live.
        let mut live = state.config.write().await;
        let mut cfg = live.clone();
        let mut imported = 0u32;
        for dk in discovered {
            if !cfg.tokens.keys.iter().any(|k| k.value == dk.value) {
                let is_first = !cfg.tokens.keys.iter().any(|k| k.provider == dk.provider);
                cfg.tokens.keys.push(ApiKey {
                    id: uuid::Uuid::new_v4().to_string(),
                    name: dk.suggested_name.clone(),
                    provider: dk.provider,
                    value: dk.value,
                    active: is_first,
                });
                imported += 1;
            }
        }
        if imported > 0 {
            match config::save(&cfg).await {
                Ok(_) => {
                    *live = cfg;
                    tracing::info!("Auto-imported {} API key(s)", imported);
                }
                Err(e) => tracing::error!(
                    "Found {} API key(s) in agent configs but saving them FAILED: {e:#}; none \
                     was imported",
                    imported
                ),
            }
        }
    }

    // Start workflow engine
    let engine = workflow_engine.clone();
    tokio::spawn(async move { engine.start().await });

    // 0.10.0 — Continual Learning staleness sweep (hourly). Mirror of the spawn
    // in backend/src/main.rs (feature in the lib, spawn per-binary).
    let learning_sweep = std::sync::Arc::new(kronn::core::learning_sweep::LearningSweep::new(
        state.db.clone(),
    ));
    tokio::spawn(async move { learning_sweep.start().await });

    // KT-1692 — probe every API connection's token at start and once a day, so
    // an expired or revoked one is flagged before a workflow needs it.
    kronn::core::token_checks::spawn_scheduler(state.clone());

    // KT-984 — periodic, chunked run retention. Mirror of the spawn in
    // backend/src/main.rs (feature in the lib, spawn per-binary).
    kronn::core::run_retention::spawn(state.db.clone(), state.config.clone());
    // KT-1197 — the server binary's periodic sweep of what no record names any more.
    kronn::api::disk::spawn_periodic_sweep(state.db.clone());
    // KT-2141 — drop what interrupted database copies left behind.
    kronn::core::backup_files::spawn_boot_sweep(state.db.path().clone());

    // Start WS client manager for multi-user sync
    let ws_state = state.clone();
    tokio::spawn(async move { kronn::core::ws_client::run(ws_state).await });

    // Start wake lock watcher (toggles OS wake lock based on active cron workflows)
    tokio::spawn(wake_lock_watcher(database));

    // KT-915 — render the resources of every project ahead of its first
    // listing, and again after they are edited. Mirror of the spawn in
    // backend/src/main.rs (feature in the lib, spawn per-binary).
    let prewarm = kronn::api::projects::resource_prewarm::Prewarm::start(state.db.clone());

    // Static files carry the host frame policy: with no Tauri CSP, this header
    // is what makes the webview refuse a site that is not allowed.
    let frontend_service = kronn::api::live_pages::serve_app_documents(&dist_dir, state.clone());

    // Build API router
    let api_router = build_router(state);

    let app = desktop_app(api_router, frontend_service);

    let addr = format!("{}:{}", bind_host, port);
    let listener = if kronn::core::net_expose::is_exposed_host(&bind_host) {
        // Every interface is wanted: release the loopback reservation and
        // re-bind; a failure ends startup and `wait_for_backend` reports it.
        drop(reserved);
        tokio::net::TcpListener::bind(&addr).await?
    } else {
        reserved.set_nonblocking(true)?;
        tokio::net::TcpListener::from_std(reserved)?
    };
    kronn::core::net_expose::record_bound_host(&bind_host);
    tracing::info!("Kronn ready on http://{}", addr);

    kronn::core::peer_links::start_accepting_requests();
    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await;
    prewarm.stop().await;
    served?;
    Ok(())
}

/// /api/* → backend, /* → frontend. No COEP/COOP: require-corp blocks every allowed
/// third-party player; without isolation TTS/STT run single-threaded WASM, as on Docker.
fn desktop_app(api_router: axum::Router, frontend_service: axum::Router) -> axum::Router {
    axum::Router::new()
        .merge(api_router)
        .fallback_service(frontend_service)
}

struct BackendInfo {
    port: u16,
    /// `instance` value this launch's backend serves on /api/health.
    instance: String,
    startup_error: std::sync::Mutex<Option<String>>,
}

#[tauri::command]
async fn wait_for_backend(info: tauri::State<'_, BackendInfo>) -> Result<String, String> {
    for _ in 0..BACKEND_STARTUP_ATTEMPTS {
        if let Some(message) = info
            .startup_error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
        {
            return Err(message);
        }
        if probe_kronn_backend(info.port, &info.instance).is_some() {
            return Ok(format!("http://127.0.0.1:{}", info.port));
        }
        tokio::time::sleep(BACKEND_STARTUP_POLL).await;
    }

    let message = format!(
        "Kronn could not start its local service on http://127.0.0.1:{}. Check the application logs, then retry.",
        info.port
    );
    *info
        .startup_error
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(message.clone());
    Err(message)
}

/// Rebuild the tray menu in the app language the frontend reports (at start-up
/// and on every language change); the menu is otherwise built once at launch.
#[tauri::command]
fn set_tray_language(app: tauri::AppHandle, language: String) -> Result<(), String> {
    let menu = build_tray_menu(&app, &language).map_err(|e| e.to_string())?;
    if let Some(tray) = app.tray_by_id("main") {
        tray.set_menu(Some(menu)).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn build_tray_menu<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    language: &str,
) -> tauri::Result<tauri::menu::Menu<R>> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder};
    let labels = tray_labels::labels_for(language);
    let open_item = MenuItemBuilder::with_id("open", labels.open).build(app)?;
    let quit_item = MenuItemBuilder::with_id("quit", labels.quit).build(app)?;
    MenuBuilder::new(app)
        .item(&open_item)
        .separator()
        .item(&quit_item)
        .build()
}

/// Relaunch the desktop app — used by the "Allow connections from other
/// devices" toggle, whose host change only takes effect on a re-bind.
#[tauri::command]
fn restart_app(app: tauri::AppHandle) {
    match self_restart_command() {
        Ok(mut command) => {
            if let Err(error) = command.spawn() {
                tracing::error!("failed to restart the desktop app: {error}");
                return;
            }
        }
        Err(error) => {
            tracing::error!("failed to restart the desktop app: {error}");
            return;
        }
    }
    app.cleanup_before_exit();
    std::process::exit(0);
}

/// The relaunched app: a declared exception (design note §9), its own
/// environment without the forbidden names, and the operator's key override
/// and auth token handed back, since they left this process's environment.
fn self_restart_command() -> std::io::Result<std::process::Command> {
    let mut command = kronn::core::cmd::full_env_sync_cmd(
        std::env::current_exe()?,
        kronn::core::cmd::FullEnvReason::SelfRestart,
    );
    command.args(std::env::args_os().skip(1));
    if let Some(key) = kronn::core::keyvault::KeyStore::env_override() {
        command.env(kronn::core::keyvault::ENV_KEK, key);
    }
    // The operator's token too: with the key locked it is the only token.
    if let Some(token) = kronn::core::config::taken_env_auth_token() {
        command.env("KRONN_AUTH_TOKEN", token);
    }
    Ok(command)
}

/// Open the native folder picker. Dismissal returns an empty list.
#[tauri::command]
async fn pick_folders(app: tauri::AppHandle) -> Result<Vec<String>, String> {
    use tauri_plugin_dialog::DialogExt;

    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folders(move |chosen| {
        // The receiver is only dropped if the app is going away.
        let _ = tx.send(chosen);
    });
    let chosen = rx
        .await
        .map_err(|_| "the folder dialog was closed by the application".to_string())?;
    Ok(chosen
        .unwrap_or_default()
        .into_iter()
        .filter_map(|file| file.into_path().ok())
        .map(|path| path.display().to_string())
        .collect())
}

/// Bind the saved desktop port (or a free one) and record a first choice.
fn reserve_backend_port() -> std::io::Result<port::ChosenPort> {
    let path = config::config_dir()
        .ok()
        .map(|dir| port::port_file_path(&dir));
    let persisted = path
        .as_deref()
        .map_or(port::Persisted::Missing, port::read_persisted);
    if persisted == port::Persisted::Invalid {
        tracing::warn!(
            "Ignoring an invalid {}: expected {{\"port\": <1024-65535>}}",
            port::PORT_FILE
        );
    }
    let chosen = port::choose_port(persisted.port(), port::bind_loopback)?;
    if port::should_persist(&persisted)
        && let Some(path) = path.as_deref()
        && let Err(error) = port::write_persisted(path, chosen.port)
    {
        tracing::warn!(
            "Cannot save the desktop port to {}: {error}",
            path.display()
        );
    }
    tracing::info!(
        "Embedded backend port {} ({})",
        chosen.port,
        if chosen.reused { "saved" } else { "new" }
    );
    Ok(chosen)
}

// ── Main ───────────────────────────────────────────────────────────────────

fn main() {
    // The update banner then only offers a release that has an installer.
    kronn::core::child_env::set_var(kronn::api::version::DESKTOP_APP_ENV, "1");
    // An operator-set KRONN_AUTH_TOKEN leaves the environment before any thread
    // or child starts; the backend stores or uses it (KT-1006, KT-1007).
    let env_token = kronn::core::config::take_env_auth_token();
    kronn::core::keyvault::take_env_kek();
    // GUI apps on macOS/Linux inherit a minimal PATH that lacks user-installed
    // binaries (npm global, homebrew, cargo…). A live write: before any thread.
    let path_log = enrich_path();
    // The system webview starts its own helpers (WebKitGTK, WebView2) with
    // this process's environment: only an allow-list stays live.
    kronn::core::child_env::withhold_process_environment();
    // Initialize tracing
    // stdout plus the data directory's kronn.log, the log the user can read.
    {
        use tracing_subscriber::prelude::*;
        let file_layer = config::config_dir()
            .ok()
            .and_then(|dir| {
                std::fs::create_dir_all(&dir).ok()?;
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(dir.join("kronn.log"))
                    .ok()
            })
            .map(|file| {
                tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_writer(std::sync::Arc::new(file))
            });
        tracing_subscriber::registry()
            .with(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "kronn=info".into()),
            )
            .with(tracing_subscriber::fmt::layer().with_writer(std::io::stdout))
            .with(file_layer)
            .init();
    }
    log_startup(path_log);
    kronn::core::config::warn_secrets_taken_from_env(env_token.is_some());

    // Acquire ownership before constructing the UI. Reusing another process's
    // HTTP listener is unsafe even when versions match: that server can have a
    // different origin policy, runtime state or binary than this desktop app.
    let (mut data_dir_lock, startup_error) = match config::acquire_data_dir_lock() {
        Ok(lock) => (Some(lock), None),
        Err(error) => {
            let message = format!(
                "Kronn cannot start its local service because another Kronn instance is already using this data directory. Quit the other desktop, CLI, dev or Docker instance, then retry.\n\n{error}"
            );
            tracing::error!("{message}");
            (None, Some(message))
        }
    };
    // The port is chosen and held only by the data-directory owner, so two
    // launches never race on the saved value.
    let mut startup_error = startup_error;
    let mut reserved_listener = None;
    let mut port = 0;
    if data_dir_lock.is_some() {
        match reserve_backend_port() {
            Ok(chosen) => {
                port = chosen.port;
                reserved_listener = Some(chosen.listener);
            }
            Err(error) => {
                let message = format!(
                    "Kronn cannot reserve a local port for its service: {error}. Check the application logs, then retry."
                );
                tracing::error!("{message}");
                startup_error = Some(message);
            }
        }
    }
    let nonce = uuid::Uuid::new_v4().to_string();
    let instance = kronn::api::health::instance_tag(&nonce);
    kronn::api::health::set_instance_nonce(nonce);

    // Extract frontend dist (embedded in binary for production, filesystem for dev)
    let dist_dir = extract_frontend_dist();

    // Launch Tauri app — webview loads from the backend HTTP server (not custom protocol)
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(BackendInfo {
            port,
            instance,
            startup_error: std::sync::Mutex::new(startup_error),
        })
        .invoke_handler(tauri::generate_handler![
            wait_for_backend,
            restart_app,
            set_tray_language,
            pick_folders
        ])
        .setup(move |app| {
            use tauri::Manager;

            // Resolve resources through Tauri instead of guessing AppImage/.app/
            // NSIS layouts. The backend is started only after this environment
            // override is ready, so its DocsSidecar always sees the bundled
            // executable on first boot.
            match app.path().resource_dir() {
                Ok(resource_dir) => {
                    let mcp_sidecar = bundled_mcp_sidecar_path(&resource_dir);
                    if mcp_sidecar.is_file() || !cfg!(debug_assertions) {
                        kronn::core::child_env::set_overlay_var(
                            "KRONN_INTERNAL_MCP_EXECUTABLE",
                            &mcp_sidecar,
                        );
                        if !mcp_sidecar.is_file() {
                            tracing::error!(
                                "Bundled MCP bridge missing at {}; repair the installation",
                                mcp_sidecar.display()
                            );
                        }
                    }
                    let docs_sidecar = bundled_docs_sidecar_path(&resource_dir);
                    if docs_sidecar.is_file() {
                        kronn::core::child_env::set_overlay_var(
                            "KRONN_DOCS_SIDECAR",
                            &docs_sidecar,
                        );
                        tracing::info!(
                            "Bundled document sidecar configured at {}",
                            docs_sidecar.display()
                        );
                    } else {
                        tracing::warn!(
                            "Bundled document sidecar missing at {}",
                            docs_sidecar.display()
                        );
                    }
                }
                Err(error) => {
                    if !cfg!(debug_assertions) {
                        kronn::core::child_env::set_overlay_var(
                            "KRONN_INTERNAL_MCP_EXECUTABLE",
                            "",
                        );
                    }
                    // Document generation is optional. A damaged/missing
                    // sidecar must not terminate or relaunch the whole desktop.
                    tracing::warn!("Unable to resolve bundled resources: {error}");
                }
            }

            // Start the backend only when this process owns the data directory.
            if let (Some(data_dir_lock), Some(reserved)) =
                (data_dir_lock.take(), reserved_listener.take())
            {
                let backend_port = port;
                let app_handle = app.handle().clone();
                std::thread::spawn(move || {
                    let rt = kronn::runtime_builder()
                        .build()
                        .expect("Failed to create Tokio runtime");
                    rt.block_on(async {
                        if let Err(e) = start_backend(
                            backend_port,
                            reserved,
                            dist_dir,
                            data_dir_lock,
                            env_token,
                        )
                        .await
                        {
                            tracing::error!("Backend failed: {}", e);
                            let message =
                                format!("Kronn's local service stopped during startup: {e:#}");
                            *app_handle
                                .state::<BackendInfo>()
                                .startup_error
                                .lock()
                                .unwrap_or_else(std::sync::PoisonError::into_inner) =
                                Some(message.clone());
                        }
                    });
                });
            }
            // Keep setup non-blocking so the bundled loading state paints
            // immediately. The frontend awaits `wait_for_backend`, then
            // navigates to the verified same-origin loopback service.

            // ── System tray menu ──
            use tauri::tray::TrayIconEvent;

            let tray_menu = build_tray_menu(app.handle(), &tray_labels::system_language())?;

            if let Some(tray) = app.tray_by_id("main") {
                tray.set_menu(Some(tray_menu))?;

                // Handle tray menu clicks
                tray.on_menu_event(move |app, event| match event.id().as_ref() {
                    "open" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.unminimize();
                            let _ = w.set_focus();
                        }
                    }
                    "quit" => {
                        wake_lock::release();
                        app.exit(0);
                    }
                    _ => {}
                });

                // Double-click tray icon → show window
                tray.on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::DoubleClick { .. } = event
                        && let Some(w) = tray.app_handle().get_webview_window("main")
                    {
                        let _ = w.show();
                        let _ = w.unminimize();
                        let _ = w.set_focus();
                    }
                });
            }

            Ok(())
        })
        // Intercept window close → hide to tray instead of quitting
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                // Prevent the window from actually closing — just hide it
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .run(tauri::generate_context!())
        .expect("Error while running Kronn Desktop");
}

#[cfg(test)]
mod enrich_path_tests {
    use super::*;
    use std::fs;

    fn bind_for(host: &str, proxy_declared: bool) -> kronn::core::net_expose::BootBind {
        kronn::core::net_expose::boot_bind(host, false, None, false, proxy_declared)
    }

    #[test]
    fn the_lan_guard_treats_every_bind_all_host_alike() {
        // A declared proxy is the only way a bind-all host stays reachable (KT-1596):
        // the unauthenticated API behind it is refused for `::` as for `0.0.0.0`.
        for host in ["0.0.0.0", "::"] {
            let bind = bind_for(host, true);
            assert!(
                embedded_lan_guard(&bind, false, false, false).is_some(),
                "{host}"
            );
            assert!(
                embedded_lan_guard(&bind, true, false, false).is_some(),
                "{host}"
            );
            assert!(
                embedded_lan_guard(&bind, true, true, false).is_none(),
                "{host}"
            );
            assert!(
                embedded_lan_guard(&bind, false, false, true).is_none(),
                "{host}"
            );
        }
        assert!(embedded_lan_guard(&bind_for("127.0.0.1", false), false, false, false).is_none());
        // `::` survives configure_embedded_server, so the plan must see it.
        let mut config = config::default_config();
        config.server.host = "::".into();
        configure_embedded_server(&mut config.server, 53591);
        assert_eq!(config.server.host, "::");
    }

    #[test]
    fn a_stale_exposed_config_starts_the_embedded_server_on_loopback() {
        // KT-1596: the config asks for LAN exposure, nothing carries TLS. The app
        // must come up on 127.0.0.1 (the webview's address) instead of the
        // startup-error screen, and the unauthenticated-LAN guard has nothing left
        // to refuse since nobody can reach it.
        for host in ["0.0.0.0", "::"] {
            let mut config = config::default_config();
            config.server.host = host.into();
            configure_embedded_server(&mut config.server, 53591);
            let bind = embedded_boot_bind(&config.server);
            assert_eq!(bind.bind_host, "127.0.0.1", "{host}");
            assert_eq!(
                bind.reason,
                kronn::core::net_expose::BindReason::PlainHttpFellBackToLoopback
            );
            assert!(bind.fatal.is_none());
            assert!(bind.notice().is_some());
            assert!(embedded_lan_guard(&bind, false, false, false).is_none());
        }
    }

    #[test]
    fn a_declared_proxy_keeps_the_embedded_server_on_loopback() {
        let mut config = config::default_config();
        config.server.host = "0.0.0.0".into();
        config.server.tls_terminated_by_proxy = true;
        configure_embedded_server(&mut config.server, 53591);
        let bind = embedded_boot_bind(&config.server);
        assert_eq!(bind.bind_host, "127.0.0.1");
        assert_eq!(
            bind.reason,
            kronn::core::net_expose::BindReason::ProxyOnLoopback
        );
        assert!(bind.reachable_from_network);
    }

    #[test]
    fn embedded_listener_preserves_the_saved_cli_port() {
        for saved_port in [3140, 4242] {
            for host in ["127.0.0.1", "0.0.0.0"] {
                let mut config = config::default_config();
                config.server.port = saved_port;
                config.server.host = host.into();
                configure_embedded_server(&mut config.server, 53591);

                assert_eq!(config.server.listening_port(), 53591);
                assert_eq!(config.server.host, host);
                let serialized = serde_json::to_string(&config).unwrap();
                assert!(!serialized.contains("runtime_port"));
                let reloaded: kronn::models::AppConfig = serde_json::from_str(&serialized).unwrap();
                assert_eq!(reloaded.server.port, saved_port);
                assert_eq!(reloaded.server.listening_port(), saved_port);
            }
        }
    }

    #[test]
    fn bundled_mcp_uses_the_installed_resource_directory() {
        let root = std::path::Path::new("Installed Kronn é");
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let destination = config["bundle"]["resources"]["resources/mcp-sidecar/"]
            .as_str()
            .expect("MCP resources included in the installer");
        let filename = if cfg!(windows) {
            "kronn-mcp.exe"
        } else {
            "kronn-mcp"
        };
        assert_eq!(
            bundled_mcp_sidecar_path(root),
            root.join(destination).join("kronn-mcp").join(filename)
        );
    }

    #[test]
    fn bundled_docs_sidecar_uses_tauri_resource_layout() {
        let resource_dir = std::path::Path::new("/tmp/kronn-resources");
        let path = bundled_docs_sidecar_path(resource_dir);
        assert!(path.starts_with(resource_dir));
        assert!(path.to_string_lossy().contains("sidecars"));
        assert!(path.to_string_lossy().contains("kronn-docs"));
        if cfg!(windows) {
            assert!(path.ends_with("kronn-docs.exe"));
        } else {
            assert!(path.ends_with("kronn-docs"));
        }
    }

    #[test]
    fn backend_probe_accepts_kronn_health_and_rejects_an_unrelated_listener() {
        fn serve_once(body: &'static str) -> u16 {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                let mut request = [0_u8; 512];
                let _ = stream.read(&mut request);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).unwrap();
            });
            port
        }

        assert_eq!(
            probe_kronn_backend(
                serve_once(r#"{"ok":true,"version":"0.9.5","instance":"ours"}"#),
                "ours"
            ),
            Some("0.9.5".into())
        );
        assert_eq!(
            probe_kronn_backend(serve_once(r#"{"ok":false,"instance":"ours"}"#), "ours"),
            None
        );
        // Another Kronn, or one predating the instance tag, is never adopted.
        assert_eq!(
            probe_kronn_backend(
                serve_once(r#"{"ok":true,"version":"99.0.0","instance":"theirs"}"#),
                "ours"
            ),
            None
        );
        assert_eq!(
            probe_kronn_backend(serve_once(r#"{"ok":true,"version":"0.14.2"}"#), "ours"),
            None
        );
    }

    #[test]
    fn a_foreign_kronn_on_the_saved_port_forces_a_fallback_and_is_not_adopted() {
        let foreign = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let saved = foreign.local_addr().unwrap().port();
        let ours = kronn::api::health::instance_tag("our-launch");
        let theirs = kronn::api::health::instance_tag("their-launch");
        std::thread::spawn(move || {
            for stream in foreign.incoming().take(1) {
                let mut stream = stream.unwrap();
                let mut request = [0_u8; 512];
                let _ = stream.read(&mut request);
                let body = format!(r#"{{"ok":true,"version":"0.14.3","instance":"{theirs}"}}"#);
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                stream.write_all(response.as_bytes()).unwrap();
            }
        });

        let chosen = port::choose_port(Some(saved), port::bind_loopback).unwrap();
        assert_ne!(chosen.port, saved, "the busy saved port is not reused");
        assert!(!port::should_persist(&port::Persisted::Port(saved)));
        assert_eq!(probe_kronn_backend(saved, &ours), None);
    }

    #[test]
    fn packaged_backend_gets_a_realistic_first_boot_window() {
        let timeout = BACKEND_STARTUP_POLL * BACKEND_STARTUP_ATTEMPTS as u32;
        assert!(timeout >= std::time::Duration::from_secs(60));
        assert!(timeout <= std::time::Duration::from_secs(90));
    }

    #[test]
    fn desktop_backend_retains_the_data_directory_lock_in_app_state() {
        let lock = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let state = desktop_app_state(
            Arc::new(RwLock::new(config::default_config())),
            Arc::new(Database::open_in_memory().unwrap()),
            1,
            lock,
        );

        assert!(state.data_dir_lock.is_some());
    }

    /// Allowed third-party players must load: no response opts into cross-origin
    /// isolation, and the frame policy reaches the webview untouched.
    #[tokio::test]
    async fn desktop_responses_carry_no_isolation_and_keep_the_frame_policy() {
        use tower::ServiceExt;
        let lock = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let state = desktop_app_state(
            Arc::new(RwLock::new(config::default_config())),
            Arc::new(Database::open_in_memory().unwrap()),
            1,
            lock,
        );
        state.config.write().await.embed_allowed_origins =
            vec!["https://www.youtube.com".to_string()];
        let dist = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../frontend/dist");
        let app = desktop_app(
            build_router(state.clone()),
            kronn::api::live_pages::serve_app_documents(&dist, state),
        );

        for uri in ["/", "/api/health"] {
            let response = app
                .clone()
                .oneshot(
                    axum::http::Request::builder()
                        .uri(uri)
                        .header("accept", "text/html")
                        .body(axum::body::Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            let headers = response.headers();
            assert!(
                headers.get("cross-origin-embedder-policy").is_none(),
                "{uri}"
            );
            assert!(headers.get("cross-origin-opener-policy").is_none(), "{uri}");
            if uri == "/" {
                assert_eq!(response.status(), axum::http::StatusCode::OK);
                assert_eq!(
                    headers["content-security-policy"],
                    "frame-src 'self' https://www.youtube.com; \
                     child-src 'self' https://www.youtube.com; worker-src 'self' blob:"
                );
            }
        }
    }

    #[test]
    fn tauri_capabilities_allow_only_the_required_commands_per_origin() {
        let local: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/main-local.json")).unwrap();
        let remote: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/backend-origin.json")).unwrap();

        assert_eq!(local["windows"], serde_json::json!(["main"]));
        assert!(
            local["permissions"]
                .as_array()
                .unwrap()
                .contains(&serde_json::json!("allow-wait-for-backend"))
        );
        assert_eq!(
            remote["remote"]["urls"],
            serde_json::json!(["http://127.0.0.1:*"])
        );
        assert_eq!(
            remote["permissions"],
            serde_json::json!([
                "allow-restart-app",
                "allow-pick-folders",
                "allow-set-tray-language"
            ])
        );
        assert_eq!(remote["windows"], serde_json::json!(["main"]));
        assert_eq!(remote["local"], serde_json::json!(false));
    }

    #[test]
    fn discover_versioned_bins_finds_nvm_layout() {
        // <root>/<version>/bin layout (nvm)
        let tmp = std::env::temp_dir().join("kronn-versioned-bins-nvm");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("v18.19.0/bin")).unwrap();
        fs::create_dir_all(tmp.join("v20.10.0/bin")).unwrap();

        let bins = discover_versioned_bins(tmp.to_str().unwrap());
        assert_eq!(bins.len(), 2, "should find both nvm version bins");
        assert!(bins.iter().any(|p| p.ends_with("v18.19.0/bin")));
        assert!(bins.iter().any(|p| p.ends_with("v20.10.0/bin")));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn discover_versioned_bins_finds_fnm_layout() {
        // <root>/<version>/installation/bin layout (fnm)
        let tmp = std::env::temp_dir().join("kronn-versioned-bins-fnm");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("v20.10.0/installation/bin")).unwrap();

        let bins = discover_versioned_bins(tmp.to_str().unwrap());
        assert_eq!(bins.len(), 1);
        assert!(bins[0].ends_with("v20.10.0/installation/bin"));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn discover_versioned_bins_returns_empty_on_missing_root() {
        let bins = discover_versioned_bins("/nonexistent/path/zzz-kronn-test");
        assert!(bins.is_empty());
    }

    #[test]
    fn discover_versioned_bins_skips_versions_without_bin() {
        // Version dirs without a bin/ are silently skipped (e.g. partial install)
        let tmp = std::env::temp_dir().join("kronn-versioned-bins-partial");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(tmp.join("v18.19.0/bin")).unwrap();
        fs::create_dir_all(tmp.join("v20.10.0-broken")).unwrap();

        let bins = discover_versioned_bins(tmp.to_str().unwrap());
        assert_eq!(bins.len(), 1, "broken version dir must be skipped");

        let _ = fs::remove_dir_all(&tmp);
    }

    /// A failing login shell returns no PATH and leaves a message for the
    /// log, which starts after `enrich_path` runs (nothing is dropped).
    #[cfg(unix)]
    #[test]
    fn shell_path_from_user_shell_reports_a_failing_shell() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("kronn-shell-probe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let shell = dir.join("failing-shell");
        std::fs::write(&shell, "#!/bin/sh\necho broken >&2\nexit 3\n").unwrap();
        std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
        let prev = kronn::core::child_env::var("SHELL").ok();
        kronn::core::child_env::set_var("SHELL", &shell);
        let mut log = Vec::new();
        let result = shell_path_from_user_shell(&mut log);
        match prev {
            Some(s) => kronn::core::child_env::set_var("SHELL", s),
            None => kronn::core::child_env::remove_var("SHELL"),
        }
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(result, None);
        assert!(
            log.iter()
                .any(|(_, message)| message.contains("exited with") && message.contains("broken")),
            "{log:?}"
        );
    }

    /// The startup PATH code runs before tracing exists: it must collect its
    /// messages instead of emitting them, or they are lost.
    #[test]
    fn startup_path_code_emits_no_tracing_event() {
        let source = include_str!("main.rs");
        for signature in [
            "fn enrich_path() -> StartupLog {",
            "fn shell_path_from_user_shell(log: &mut StartupLog) -> Option<String> {",
        ] {
            let start = source.find(signature).unwrap();
            let body = &source[start..start + source[start..].find("\n}\n").unwrap()];
            for event in [
                "tracing::error!",
                "tracing::warn!",
                "tracing::info!",
                "tracing::debug!",
            ] {
                assert!(!body.contains(event), "{signature} uses {event}");
            }
        }
    }
}

#[cfg(test)]
mod self_restart_tests {
    /// The relaunched app never inherits the admin token or the raw key from
    /// this process's environment (B4-08).
    #[test]
    fn the_relaunch_drops_the_forbidden_names() {
        let command = super::self_restart_command().unwrap();
        for name in kronn::core::child_env::FORBIDDEN {
            assert!(
                command
                    .get_envs()
                    .any(|(key, value)| key == *name && value.is_none()),
                "{name} is not removed from the relaunch"
            );
        }
        assert_eq!(
            command.get_program(),
            std::env::current_exe().unwrap().as_os_str()
        );
    }
}
