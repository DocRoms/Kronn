//! Cross-platform command helpers.
//!
//! On Windows, every `Command::new()` spawns a visible console window by default.
//! These helpers apply the `CREATE_NO_WINDOW` flag so background processes (git, wsl.exe, etc.)
//! run invisibly — critical for the Tauri desktop app experience.
//!
//! On Windows, they also resolve bare program names (`"npx"`, `"git"`, `"node"`)
//! to their fully-qualified path (`npx.cmd`, `git.exe`, `node.exe`) via `which`.
//! Without this, `Command::new("npx")` fails with "program not found" because
//! Win32 `CreateProcess` refuses to execute `.cmd`/`.bat` wrappers when called
//! by their bare name — only `.exe` works without an extension. Reported by a
//! Windows user (npm-installed Node.js, `npx` accessible in PowerShell, but
//! Kronn raised "Spawn failed for npx: program not found").

use std::ffi::OsStr;
#[cfg(target_os = "windows")]
use std::path::PathBuf;

/// Windows: CREATE_NO_WINDOW flag prevents a console window from appearing.
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

/// On Windows, resolve a bare program name to its full path so `.cmd`/`.bat`
/// wrappers (npx, npm, yarn, pnpm…) can be spawned. No-op for paths that
/// already point at a real file (absolute, contains `\` or `/`, or has an
/// extension). Returns `None` when `which` can't find the binary — caller
/// falls back to the original input so the existing "program not found"
/// error path still surfaces.
#[cfg(target_os = "windows")]
fn resolve_windows_program(program: &OsStr) -> Option<PathBuf> {
    let s = program.to_str()?;
    // Already an explicit path or has an extension — let CreateProcess handle it.
    if s.contains('\\') || s.contains('/') || s.contains('.') {
        return None;
    }
    which::which(s).ok()
}

pub use crate::core::background_priority::{self, Priority};
pub use crate::core::child_env::ChildRoute;

/// The only place a process is constructed (clippy's `disallowed_methods`
/// refuses `Command::new` elsewhere). No environment is applied yet.
#[allow(clippy::disallowed_methods)]
fn raw_async(program: &OsStr) -> tokio::process::Command {
    #[cfg(target_os = "windows")]
    let mut cmd = match resolve_windows_program(program) {
        Some(path) => tokio::process::Command::new(path),
        None => tokio::process::Command::new(program),
    };
    #[cfg(not(target_os = "windows"))]
    let cmd = tokio::process::Command::new(program);
    #[cfg(target_os = "windows")]
    cmd.creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[allow(clippy::disallowed_methods)]
fn raw_sync(program: &OsStr) -> std::process::Command {
    #[cfg(target_os = "windows")]
    let mut cmd = match resolve_windows_program(program) {
        Some(path) => std::process::Command::new(path),
        None => std::process::Command::new(program),
    };
    #[cfg(not(target_os = "windows"))]
    let cmd = std::process::Command::new(program);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Set by [`arm_real_agent_guard_for_tests`], read by [`real_agents_forbidden`].
static REAL_AGENT_GUARD_ARMED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Arms the real-agent guard for the rest of this process. The integration
/// crates in `backend/tests` link the library without `cfg(test)`, so the guard
/// the library's own tests get from `cfg(test)` reaches them through this call,
/// made once by `tests/it.rs` before any test runs (KT-1189).
///
/// A call, not an environment variable and not a cargo feature (KT-1744): a
/// feature enabled by the package being its own dev-dependency made every
/// `cargo test --lib` compile the library twice. Nothing Kronn ships calls it,
/// and no environment variable arms the guard in any build: a user's shell
/// cannot turn it on in a `kronn` they run.
#[doc(hidden)]
pub fn arm_real_agent_guard_for_tests() {
    REAL_AGENT_GUARD_ARMED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// Whether [`arm_real_agent_guard_for_tests`] was called in this process.
pub fn real_agent_guard_armed() -> bool {
    REAL_AGENT_GUARD_ARMED.load(std::sync::atomic::Ordering::SeqCst)
}

/// Whether a test is running that must not start a real agent CLI: the
/// library's own test build, or an integration test binary that armed the
/// guard. `false` in every production process, whatever its environment holds.
pub fn real_agents_forbidden() -> bool {
    let armed = crate::core::test_mode::on() || real_agent_guard_armed();
    armed && !real_agent_guard::live_probe_open()
}

/// Opt-in that lets an integration test start the machine's own OS sandbox
/// launcher (`sandbox-exec`, `bwrap`): `1`, set by the one who runs those tests
/// on purpose (CI does). It also requires it: [`skip_without_real_sandbox`].
pub const REAL_SANDBOX_ENV: &str = "KRONN_TEST_REAL_SANDBOX";

/// Why the OS sandbox launcher of the machine must not be started, when this is
/// an integration test binary that armed the guard ([`arm_real_agent_guard_for_tests`]) and was not
/// opted in with [`REAL_SANDBOX_ENV`]; `None` everywhere else (production, the
/// library's own unit tests, an opted-in run).
///
/// Without it, every agent launch a test makes is wrapped in the real
/// `sandbox-exec` on an agent route: the KT-1189 guard refuses that and aborts
/// the binary (KT-1608). A host that cannot be confined is a case Kronn
/// already handles (the launch runs unwrapped), so refusing here is what the
/// test sees on a machine with no sandbox.
pub fn real_sandbox_refusal() -> Option<String> {
    if crate::core::test_mode::on() || !real_agents_forbidden() {
        return None;
    }
    let opted_in = real_sandbox_opted_in();
    (!opted_in).then(|| {
        format!("an integration test does not start the OS sandbox of the machine ({REAL_SANDBOX_ENV}=1 opts in)")
    })
}

/// Whether `path` is a program a test controls: a stub written under the
/// temporary directory or a fixture of this crate. Anything else (a CLI the
/// developer installed under `~/.local/bin`, Homebrew, npm…) is the machine's,
/// not the test's. The detection consults it when [`real_agents_forbidden`] so
/// a test sees the same agents on every machine (KT-1189).
pub fn is_test_controlled(path: &std::path::Path) -> bool {
    let real = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let path = real(path);
    [
        std::env::temp_dir(),
        std::path::PathBuf::from("/tmp"),
        std::path::PathBuf::from(crate::BACKEND_DIR),
    ]
    .iter()
    .any(|root| path.starts_with(real(root)))
}

/// When [`real_agents_forbidden`]: no unit or API test may start a real agent
/// CLI (KT-1189).
///
/// A CLI installed on the developer's machine would make a test depend on that
/// machine (green here, red on CI), start slowly, reach the network, and write
/// into whatever `HOME` the process points at — the real one when a test does
/// not redirect it. Every agent launch and probe goes through [`async_cmd`] /
/// [`sync_cmd`], so this is the one place that sees them all.
pub mod real_agent_guard {
    use super::{is_test_controlled, ChildRoute};
    use crate::core::child_env::AgentFamily;
    use std::ffi::{OsStr, OsString};
    use std::path::{Path, PathBuf};

    /// Programs refused although their name is not an agent family's.
    const EXTRA_AGENT_BINARIES: &[&str] = &["litellm"];

    /// Plain shells: with an explicit `-c` script they are the stand-in a test
    /// gives an agent route (a loop that never exits, an `exit 3`), never an
    /// agent CLI themselves.
    const STAND_IN_SHELLS: &[&str] = &["sh", "bash", "zsh", "dash"];

    /// Real executions refused in this process, for the guard's own test.
    static REFUSED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    /// The only gate that opens the guard (KT-1495): the opt-in live vault
    /// probe, which has to start the real agent CLIs to see them refused the
    /// data directory.
    #[cfg(any(test, feature = "test-support"))]
    pub const LIVE_PROBE_GATE: &str = "KRONN_LIVE_VAULT_PROBE";

    /// Name fragment of the tests allowed to ask for [`LiveProbeAllowance`].
    #[cfg(any(test, feature = "test-support"))]
    const LIVE_PROBE_TEST: &str = "live_vault_probe_";

    /// Live probes holding an allowance right now.
    #[cfg(any(test, feature = "test-support"))]
    static LIVE_PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// Whether a live probe holds an allowance, so the guard stands down.
    /// Always `false` outside the library's own test build.
    pub fn live_probe_open() -> bool {
        if crate::core::test_mode::on() {
            #[cfg(any(test, feature = "test-support"))]
            {
                LIVE_PROBES.load(std::sync::atomic::Ordering::SeqCst) > 0
            }
            #[cfg(not(any(test, feature = "test-support")))]
            {
                unreachable!()
            }
        } else {
            false
        }
    }

    /// Whether a test thread called `thread` may open the guard, given the
    /// gate's value: the gate is exactly `1` **and** the test is a
    /// `live_vault_probe_*`. Any other test, or the probe without the gate,
    /// stays refused.
    #[cfg(any(test, feature = "test-support"))]
    pub fn live_probe_may_open(thread: Option<&str>, gate: Option<&str>) -> bool {
        gate == Some("1") && thread.is_some_and(|name| name.contains(LIVE_PROBE_TEST))
    }

    /// Held by a live probe for as long as it needs the real agents; the guard
    /// is armed again when it drops.
    #[cfg(any(test, feature = "test-support"))]
    pub struct LiveProbeAllowance(());

    #[cfg(any(test, feature = "test-support"))]
    impl Drop for LiveProbeAllowance {
        fn drop(&mut self) {
            LIVE_PROBES.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// The allowance for the calling test, when it is a `live_vault_probe_*`
    /// and [`LIVE_PROBE_GATE`] is `1`; `None` for every other caller. It is
    /// process-wide (the agent is started from tasks and blocking threads the
    /// probe does not name), so each probe runs alone in a process of its own
    /// and the gate is only ever set for a run narrowed to them.
    #[cfg(any(test, feature = "test-support"))]
    pub fn allow_live_probe() -> Option<LiveProbeAllowance> {
        let gate = crate::core::child_env::var(LIVE_PROBE_GATE).ok();
        allow_live_probe_for(std::thread::current().name(), gate.as_deref())
    }

    /// [`allow_live_probe`] for a given thread name and gate value.
    #[cfg(any(test, feature = "test-support"))]
    pub fn allow_live_probe_for(
        thread: Option<&str>,
        gate: Option<&str>,
    ) -> Option<LiveProbeAllowance> {
        if !live_probe_may_open(thread, gate) {
            return None;
        }
        LIVE_PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(LiveProbeAllowance(()))
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn refused() -> Vec<String> {
        REFUSED.lock().map(|l| l.clone()).unwrap_or_default()
    }

    /// The file `program` would run as, when it exists: a path as is, a bare
    /// name looked up on `search_path`.
    fn resolve(program: &OsStr, search_path: Option<OsString>) -> Option<PathBuf> {
        let as_path = Path::new(program);
        if as_path.components().count() > 1 {
            return as_path.is_file().then(|| as_path.to_path_buf());
        }
        let cwd = std::env::current_dir().ok()?;
        which::which_in(program, search_path, cwd).ok()
    }

    /// Whether a program called `name` is an agent CLI.
    pub fn is_agent_name(name: &str) -> bool {
        let stem = Path::new(name)
            .file_stem()
            .and_then(OsStr::to_str)
            .unwrap_or(name);
        AgentFamily::from_launch(stem, None, "") != AgentFamily::Other
            || EXTRA_AGENT_BINARIES.contains(&stem)
    }

    /// Whether `path`, found for `name`, is an agent CLI of the machine rather
    /// than a stub the test put there: detection must not see it.
    pub fn is_machine_agent(name: &str, path: &str) -> bool {
        is_agent_name(name) && !is_test_controlled(Path::new(path))
    }

    /// The real binary `program` would start on `route`, if it is an agent
    /// launch: an agent route (a probe through `npx`, a Vibe runner started as
    /// `python3`) or a program named like an agent CLI. `None` when it is not
    /// an agent, does not exist, or is a stub the test controls.
    pub fn real_agent_binary(
        program: &OsStr,
        route: ChildRoute,
        search_path: Option<OsString>,
    ) -> Option<PathBuf> {
        let name = Path::new(program)
            .file_stem()
            .and_then(OsStr::to_str)
            .unwrap_or_default();
        if STAND_IN_SHELLS.contains(&name) {
            return None;
        }
        let named_like_agent = is_agent_name(name);
        let agent_route =
            matches!(route, ChildRoute::Agent(family) if family != AgentFamily::Other);
        if !named_like_agent && !agent_route {
            return None;
        }
        resolve(program, search_path).filter(|path| !is_test_controlled(path))
    }

    /// Panics when the launch would start a real agent binary. Does nothing
    /// outside a test that forbids it ([`real_agents_forbidden`]).
    ///
    /// A panic inside a spawned tokio task is swallowed until the task is
    /// joined, and a detached refresh is never joined, so there the process is
    /// aborted instead: the test fails loudly rather than passing with a real
    /// CLI started.
    pub fn refuse_real_agent(program: &OsStr, route: ChildRoute) {
        if !super::real_agents_forbidden() {
            return;
        }
        let Some(real) = real_agent_binary(program, route, crate::core::child_env::var_os("PATH"))
        else {
            return;
        };
        let message = format!(
            "a test started the real agent binary {} (program {:?}, route {:?}, thread {:?}): \
             put a stub on PATH or inject the detection instead (KT-1189)",
            real.display(),
            program,
            route,
            std::thread::current().name(),
        );
        if let Ok(mut refused) = REFUSED.lock() {
            refused.push(message.clone());
        }
        if tokio::task::try_id().is_some() {
            eprintln!("{message}");
            std::process::abort();
        }
        panic!("{message}");
    }
}

/// A `tokio::process::Command` for `program` with the environment built for
/// `route` (KT-1006): nothing of the backend's environment beyond the route's
/// allow-list. Values the caller adds afterwards are its launch's own; a
/// caller adding any must seal again (`child_env::seal`).
///
/// Accepts anything `Command::new` accepts (`&str`, `String`, `&Path`, …).
pub fn async_cmd<S: AsRef<OsStr>>(program: S, route: ChildRoute) -> tokio::process::Command {
    async_cmd_with(program, route, Priority::Normal)
}

/// [`async_cmd`] at `priority` (KT-1633). A background spawn runs behind the
/// host's priority launcher (`taskpolicy -b`, `nice -n 10`) or, on Windows,
/// with the below-normal priority class, unless the owner switched that off
/// (Settings > Workers, or [`background_priority::BACKGROUND_PRIORITY_ENV`]). Arguments the caller
/// adds afterwards follow `program`, behind the launcher.
pub fn async_cmd_with<S: AsRef<OsStr>>(
    program: S,
    route: ChildRoute,
    priority: Priority,
) -> tokio::process::Command {
    async_cmd_planned(
        program.as_ref(),
        route,
        background_priority::plan_here(priority),
    )
}

/// [`async_cmd_with`] for an already decided [`background_priority::Plan`].
pub fn async_cmd_planned(
    program: &OsStr,
    route: ChildRoute,
    plan: background_priority::Plan,
) -> tokio::process::Command {
    real_agent_guard::refuse_real_agent(program, route);
    let (launched, prefix_args) = plan.argv(program);
    let mut cmd = raw_async(&launched);
    cmd.args(&prefix_args);
    #[cfg(target_os = "windows")]
    if plan.below_normal_class {
        cmd.creation_flags(CREATE_NO_WINDOW | background_priority::BELOW_NORMAL_PRIORITY_CLASS);
    }
    crate::core::child_env::isolate(cmd.as_std_mut(), route);
    cmd
}

/// [`async_cmd`] for a `std::process::Command`.
pub fn sync_cmd<S: AsRef<OsStr>>(program: S, route: ChildRoute) -> std::process::Command {
    sync_cmd_with(program, route, Priority::Normal)
}

/// [`sync_cmd`] at `priority` (KT-1633), as [`async_cmd_with`] does for tokio.
pub fn sync_cmd_with<S: AsRef<OsStr>>(
    program: S,
    route: ChildRoute,
    priority: Priority,
) -> std::process::Command {
    sync_cmd_planned(
        program.as_ref(),
        route,
        background_priority::plan_here(priority),
    )
}

/// [`sync_cmd_with`] for an already decided [`background_priority::Plan`].
pub fn sync_cmd_planned(
    program: &OsStr,
    route: ChildRoute,
    plan: background_priority::Plan,
) -> std::process::Command {
    real_agent_guard::refuse_real_agent(program, route);
    let (launched, prefix_args) = plan.argv(program);
    let mut cmd = raw_sync(&launched);
    cmd.args(&prefix_args);
    #[cfg(target_os = "windows")]
    if plan.below_normal_class {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW | background_priority::BELOW_NORMAL_PRIORITY_CLASS);
    }
    crate::core::child_env::isolate(&mut cmd, route);
    cmd
}

/// `git`, whose repository hooks, filters and drivers run inside it.
pub fn git_cmd() -> std::process::Command {
    sync_cmd("git", ChildRoute::Git)
}

/// [`git_cmd`] for a command that only inspects or checks out a project's
/// repository on Kronn's own behalf (`rev-parse`, `worktree add`): its hooks
/// (`post-checkout`) and a configured file-system monitor are programs the
/// repository names, and a room granted `code` on that project writes into it
/// (KT-1491). Kronn's commits, merges and pushes keep running the repository's
/// hooks on purpose (a DCO `commit-msg`, the user's `pre-push`).
pub fn project_git_cmd() -> std::process::Command {
    let mut cmd = git_cmd();
    cmd.args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
    ]);
    cmd
}

/// The `(major, minor)` of the git [`git_cmd`] runs (KT-2449). `None`: no answer.
fn git_release() -> Option<(u32, u32)> {
    static RELEASE: std::sync::OnceLock<(u32, u32)> = std::sync::OnceLock::new();
    kept_release(&RELEASE, || {
        let out = git_cmd().arg("--version").output().ok()?;
        release_of(out.status.success(), &String::from_utf8_lossy(&out.stdout))
    })
}

/// The release in `kept`, else the one `ask` gives, kept only once known: a `git --version`
/// that failed (a spawn error) is asked again instead of standing for the process's life.
fn kept_release(
    kept: &std::sync::OnceLock<(u32, u32)>,
    ask: impl FnOnce() -> Option<(u32, u32)>,
) -> Option<(u32, u32)> {
    if let Some(release) = kept.get() {
        return Some(*release);
    }
    let release = ask()?;
    Some(*kept.get_or_init(|| release))
}

/// `(major, minor)` of a successful `git --version`, from its first line
/// (`git version 2.45.1.windows.1`).
fn release_of(success: bool, output: &str) -> Option<(u32, u32)> {
    let line = output.lines().next().filter(|_| success)?.trim();
    let mut parts = line.strip_prefix("git version ")?.split(['.', ' ']);
    Some((parts.next()?.parse().ok()?, parts.next()?.parse().ok()?))
}

/// Whether the git Kronn runs reads a worktree registration's relative `gitdir`: from 2.48 on
/// (KT-2449). An older one takes it for a missing checkout and cannot lock, unlock or remove it.
/// `None`: the release is unknown, and Kronn leaves the `gitdir` as it is.
pub fn reads_relative_worktree_links() -> Option<bool> {
    git_release().map(|release| release >= (2, 48))
}

/// [`project_git_cmd`] for a checkout an agent may have reconfigured (an audit
/// step's project after its agent ran): no program its configuration names runs.
/// Hooks and fsmonitor are off; every `filter.*`, `diff.*`, `merge.*` and
/// `hook.*` entry of the EFFECTIVE configuration (includes and worktree config
/// read too) is turned off by its exact name, bytes included, passed through
/// `GIT_CONFIG_COUNT` so a name holding `=` is one key; replace refs, lazy
/// fetches (a promisor remote's upload-pack), optional index writes and the
/// signature check are off; the stat cache, `diff.relative` and `core.bare` are
/// pinned to git's defaults, and submodules are not looked into by default
/// (their own configuration is not in this listing; `.gitmodules` can override
/// that default, so a caller diffing a path that may be a submodule passes
/// `--ignore-submodules=all`). `None` when the configuration cannot be read in
/// time or declares more drivers than [`AGENT_GIT_MAX_OFF`]: nothing is run then.
pub fn agent_touched_git_cmd(repo: &std::path::Path) -> Option<std::process::Command> {
    agent_touched_git_cmd_within(repo, AGENT_GIT_CONFIG_TIMEOUT)
}

fn agent_touched_git_cmd_within(
    repo: &std::path::Path,
    timeout: std::time::Duration,
) -> Option<std::process::Command> {
    let mut list = git_cmd();
    list.arg("-C").arg(repo);
    drivers_off(list, project_git_cmd(), repo, timeout)
}

/// [`agent_touched_git_cmd`] for a lane (KT-2278): the listing and the command both
/// come from `lane`, pinned to its registration; the memo is keyed on its canonical
/// work tree.
pub(in crate::core) fn lane_without_drivers(
    lane: &crate::core::lane_git::LaneGit,
) -> Option<std::process::Command> {
    // Before `lane.command()`, which lists the hooks: a checkout that blocked git
    // runs nothing until the memo expires, as `agent_touched_git_cmd` does.
    if git_timed_out_recently(lane.work_dir()) {
        return None;
    }
    let (list, cmd) = (lane.command(), lane.command());
    drivers_off(list, cmd, lane.work_dir(), AGENT_GIT_CONFIG_TIMEOUT)
}

/// [`agent_git_output`] for a lane, through [`lane_without_drivers`].
pub(in crate::core) fn lane_output_without_drivers<S: AsRef<OsStr>>(
    lane: &crate::core::lane_git::LaneGit,
    args: &[S],
    input: &[u8],
) -> Option<Vec<u8>> {
    let cmd = lane_without_drivers(lane)?;
    bounded_git_output(cmd, lane.work_dir(), args, input, AGENT_GIT_TIMEOUT)
}

/// [`agent_touched_git_cmd`]'s switches put on `cmd`, from the configuration that
/// `list` (git on the same checkout) reads; `checkout` keys the timeout memo. Private,
/// as is [`bounded_git_output`]: a command handed in is out of the lane guard's sight.
fn drivers_off(
    mut list: std::process::Command,
    mut cmd: std::process::Command,
    checkout: &std::path::Path,
    timeout: std::time::Duration,
) -> Option<std::process::Command> {
    if git_timed_out_recently(checkout) {
        return None;
    }
    list.env("GIT_NO_LAZY_FETCH", "1")
        .args(["config", "--list", "--name-only", "--null"]);
    let started = std::time::Instant::now();
    let Some(names) = run_bounded(&mut list, &[], timeout) else {
        if started.elapsed() >= timeout {
            remember_git_timeout(checkout);
        }
        return None;
    };
    let off = driver_settings_off(&names)?;
    cmd.arg("--no-replace-objects")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .args([
            "-c",
            "log.showSignature=false",
            "-c",
            "core.trustctime=true",
            "-c",
            "core.checkStat=default",
            "-c",
            "diff.relative=false",
            "-c",
            "core.bare=false",
            "-c",
            "diff.ignoreSubmodules=all",
        ])
        .env("GIT_CONFIG_COUNT", off.len().to_string());
    for (index, (key, value)) in off.into_iter().enumerate() {
        cmd.env(format!("GIT_CONFIG_KEY_{index}"), key)
            .env(format!("GIT_CONFIG_VALUE_{index}"), value);
    }
    Some(cmd)
}

/// The settings that turn off every driver `names` (a NUL-separated
/// `config --list --name-only`) declares, each key kept byte for byte: a name
/// that is not UTF-8 turns off that very driver. `None` past
/// [`AGENT_GIT_MAX_OFF`] settings.
fn driver_settings_off(names: &[u8]) -> Option<Vec<(std::ffi::OsString, &'static str)>> {
    let mut seen = std::collections::HashSet::new();
    let mut off = Vec::new();
    for key in names.split(|byte| *byte == 0) {
        let Some(dot) = key.iter().position(|byte| *byte == b'.') else {
            continue;
        };
        let (section, rest) = (&key[..dot], &key[dot + 1..]);
        let Some(last) = rest.iter().rposition(|byte| *byte == b'.') else {
            continue;
        };
        let variables: &[(&str, &'static str)] = match section.to_ascii_lowercase().as_slice() {
            b"filter" => &[
                ("clean", ""),
                ("smudge", ""),
                ("process", ""),
                ("required", "false"),
            ],
            b"diff" => &[("textconv", ""), ("command", "")],
            b"merge" => &[("driver", "")],
            b"hook" => &[("enabled", "false")],
            _ => continue,
        };
        for (variable, value) in variables {
            let mut setting = section.to_vec();
            setting.push(b'.');
            setting.extend_from_slice(&rest[..last]);
            setting.push(b'.');
            setting.extend_from_slice(variable.as_bytes());
            if !seen.insert(setting.clone()) {
                continue;
            }
            if off.len() == AGENT_GIT_MAX_OFF {
                return None;
            }
            off.push((config_key(setting)?, *value));
        }
    }
    Some(off)
}

#[cfg(unix)]
fn config_key(bytes: Vec<u8>) -> Option<std::ffi::OsString> {
    use std::os::unix::ffi::OsStringExt;
    Some(std::ffi::OsString::from_vec(bytes))
}

/// Elsewhere an environment value is text: a name that is not is refused.
#[cfg(not(unix))]
fn config_key(bytes: Vec<u8>) -> Option<std::ffi::OsString> {
    String::from_utf8(bytes).ok().map(std::ffi::OsString::from)
}

/// More driver settings than a real configuration declares (Git LFS adds
/// four): such a configuration is refused, never handed to git one
/// environment variable per setting.
const AGENT_GIT_MAX_OFF: usize = 1024;

/// How long listing an agent-touched checkout's configuration may take.
pub const AGENT_GIT_CONFIG_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// A checkout where a git call other than `status` ran out of time (a FIFO
/// configuration, attributes or ignore file) gets no git call for this long: a
/// blocking checkout costs one wait per pass, not one per call.
const AGENT_GIT_CONFIG_RETRY: std::time::Duration = std::time::Duration::from_secs(600);

static CONFIG_TIMED_OUT: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, std::time::Instant>>,
> = std::sync::LazyLock::new(Default::default);

fn git_timed_out_recently(repo: &std::path::Path) -> bool {
    let mut timed_out = CONFIG_TIMED_OUT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    timed_out.retain(|_, at| at.elapsed() < AGENT_GIT_CONFIG_RETRY);
    timed_out.contains_key(repo)
}

fn remember_git_timeout(repo: &std::path::Path) {
    CONFIG_TIMED_OUT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(repo.to_path_buf(), std::time::Instant::now());
}

/// `git <args>` in `repo` through [`agent_touched_git_cmd`], with `input` on
/// stdin, bounded by [`AGENT_GIT_TIMEOUT`]: its stdout when git exits
/// successfully in time, `None` otherwise. A caller taking pathspecs passes
/// `--literal-pathspecs` first (`check-ignore` refuses it).
pub fn agent_git_output<S: AsRef<OsStr>>(
    repo: &std::path::Path,
    args: &[S],
    input: &[u8],
) -> Option<Vec<u8>> {
    agent_git_output_within(repo, args, input, AGENT_GIT_TIMEOUT)
}

fn agent_git_output_within<S: AsRef<OsStr>>(
    repo: &std::path::Path,
    args: &[S],
    input: &[u8],
    timeout: std::time::Duration,
) -> Option<Vec<u8>> {
    let mut cmd = agent_touched_git_cmd(repo)?;
    cmd.arg("-C").arg(repo);
    bounded_git_output(cmd, repo, args, input, timeout)
}

/// `cmd <args>` with `input` on stdin, bounded by `timeout`: its stdout when git
/// exits successfully in time, `None` otherwise; `checkout` keys the timeout memo.
fn bounded_git_output<S: AsRef<OsStr>>(
    mut cmd: std::process::Command,
    checkout: &std::path::Path,
    args: &[S],
    input: &[u8],
    timeout: std::time::Duration,
) -> Option<Vec<u8>> {
    cmd.args(args);
    let started = std::time::Instant::now();
    let output = run_bounded(&mut cmd, input, timeout);
    // Every call that ran out of time marks the checkout (a FIFO attributes or
    // ignore file blocks diff, check-ignore, ls-files…), except `status`, which
    // is legitimately slow on a huge repository: it must not turn git off for
    // the callers that read "unknown" as "no".
    let may_be_slow = args
        .iter()
        .map(AsRef::as_ref)
        .find(|arg| !arg.to_string_lossy().starts_with('-'))
        .is_some_and(|sub| sub == "status");
    if output.is_none() && !may_be_slow && started.elapsed() >= timeout {
        remember_git_timeout(checkout);
    }
    output
}

/// The longest a git call on an agent-touched checkout may take: a
/// configuration that blocks git (an include or a config file that is a FIFO)
/// fails the call instead of hanging the caller.
pub const AGENT_GIT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// Runs `cmd` with `input` on stdin, bounded by `timeout`: its stdout when it
/// exits successfully in time, `None` otherwise. On a timeout the whole
/// process group is killed (a filter or hook it started included) and reaped.
pub fn run_bounded(
    cmd: &mut std::process::Command,
    input: &[u8],
    timeout: std::time::Duration,
) -> Option<Vec<u8>> {
    match run_bounded_output(cmd, input, timeout) {
        Ok(BoundedOutput::Exited(output)) if output.status.success() => Some(output.stdout),
        _ => None,
    }
}

/// What [`run_bounded_output`] came to.
#[derive(Debug)]
pub enum BoundedOutput {
    /// The command exited in time: its status, stdout and stderr.
    Exited(std::process::Output),
    /// It was still running at the deadline: its process group was killed.
    TimedOut,
}

/// [`run_bounded`] that keeps the exit status and stderr, and says a timeout apart from a
/// failure. `Err`: the command could not be started.
pub fn run_bounded_output(
    cmd: &mut std::process::Command,
    input: &[u8],
    timeout: std::time::Duration,
) -> std::io::Result<BoundedOutput> {
    use std::io::{Read, Write};
    use std::process::Stdio;
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    own_process_group(cmd);
    let mut child = cmd.spawn()?;
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        kill_process_group(&mut child);
        return Ok(BoundedOutput::TimedOut);
    };
    let payload = input.to_vec();
    let writer = std::thread::spawn(move || stdin.write_all(&payload));
    fn drain(
        mut pipe: impl Read,
        finished: std::sync::mpsc::Sender<()>,
    ) -> std::io::Result<Vec<u8>> {
        let mut out = Vec::new();
        let result = pipe.read_to_end(&mut out).map(|_| out);
        let _ = finished.send(());
        result
    }
    let (finished, streams) = std::sync::mpsc::channel();
    let stdout_finished = finished.clone();
    let reader = std::thread::spawn(move || drain(stdout, stdout_finished));
    let errors = std::thread::spawn(move || drain(stderr, finished));
    let deadline = std::time::Instant::now() + timeout;
    // EOF normally coincides with exit. Wake on both readers instead of
    // rounding every short git call up to the next poll (KT-2041). A grandchild
    // can keep either pipe open after exit, so both waits share the deadline.
    for _ in 0..2 {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if matches!(
            streams.recv_timeout(left),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout)
        ) {
            kill_process_group(&mut child);
            return Ok(BoundedOutput::TimedOut);
        }
    }
    // A child can close both streams and keep running.
    let mut pause = std::time::Duration::from_millis(1);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(pause);
                pause = (pause * 2).min(std::time::Duration::from_millis(10));
            }
            _ => {
                // The threads are left to end with the killed group's pipes:
                // a joined reader could wait on an escaped grandchild.
                kill_process_group(&mut child);
                return Ok(BoundedOutput::TimedOut);
            }
        }
    };
    drop(writer);
    let joined = |handle: std::thread::JoinHandle<std::io::Result<Vec<u8>>>| {
        handle
            .join()
            .map_err(|_| std::io::Error::other("a pipe reader panicked"))?
    };
    let stdout = joined(reader)?;
    let stderr = joined(errors)?;
    Ok(BoundedOutput::Exited(std::process::Output {
        status,
        stdout,
        stderr,
    }))
}

/// Starts `cmd` as the leader of a process group of its own, so that a filter or hook it
/// starts is killed with it.
pub fn own_process_group(cmd: &mut std::process::Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = cmd;
}

/// SIGKILL to the process group `pgid`, by kill(2) and never through a `kill`
/// program: procps-ng 4.0 reads `kill -9 -10313` as `kill(-1)`, every process
/// the backend may signal (KT-2378). Group 0, group 1 and the backend's own
/// group are refused and logged.
#[cfg(unix)]
pub fn kill_group(pgid: u32) {
    // SAFETY: getpgrp(2) only reads this process's group.
    let own = unsafe { libc::getpgrp() };
    let Some(group) = group_to_kill(pgid, own) else {
        tracing::warn!("Refused to kill process group {pgid}: not a child's own group");
        return;
    };
    // SAFETY: a plain signal to a group checked above.
    unsafe {
        libc::kill(-group, libc::SIGKILL);
    }
}

/// The group [`kill_group`] may signal: never 0 (the caller's own group),
/// 1 (every process) nor `own`.
#[cfg(unix)]
fn group_to_kill(pgid: u32, own: libc::pid_t) -> Option<libc::pid_t> {
    libc::pid_t::try_from(pgid)
        .ok()
        .filter(|group| *group > 1 && *group != own)
}

/// `taskkill /T /F` on `pid`: Windows stops a process with every process it
/// started, as [`kill_group`] does on unix.
#[cfg(any(windows, test, feature = "test-support"))]
pub fn taskkill_tree(pid: u32) -> std::process::Command {
    let mut stop = sync_tool_cmd("taskkill");
    stop.args(["/PID", &pid.to_string(), "/T", "/F"]);
    stop
}

/// Stop the Windows process tree and reap its leader, retaining the raw status.
#[cfg(windows)]
pub async fn stop_windows_tree(
    child: &mut tokio::process::Child,
) -> std::io::Result<std::process::ExitStatus> {
    stop_windows_tree_with(child, taskkill_tree).await
}

// Keep the handle until the tree stop finishes. Never use a saved PID after
// wait, and don't let a missing or stuck taskkill prevent direct cleanup.
#[cfg(any(windows, all(test, feature = "full-tests", unix)))]
async fn stop_windows_tree_with(
    child: &mut tokio::process::Child,
    tree_command: impl FnOnce(u32) -> std::process::Command,
) -> std::io::Result<std::process::ExitStatus> {
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(3);
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    if let Some(pid) = child.id() {
        let mut stop = tokio::process::Command::from(tree_command(pid));
        stop.kill_on_drop(true);
        match tokio::time::timeout(LIMIT, stop.output()).await {
            Ok(Ok(output)) if output.status.success() => {}
            _ => tracing::warn!("Could not confirm the end of the process tree"),
        }
    }
    if let Some(status) = child.try_wait()? {
        return Ok(status);
    }
    child.start_kill()?;
    tokio::time::timeout(LIMIT, child.wait()).await?
}

/// Kills the process group `child` leads (see [`own_process_group`]) and reaps it.
pub fn kill_process_group(child: &mut std::process::Child) {
    #[cfg(unix)]
    if let Ok(pid) = i32::try_from(child.id()) {
        // SAFETY: plain kill(2) on the group this child leads.
        unsafe {
            libc::kill(-pid, libc::SIGKILL);
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// A deadline on a child whose output the caller streams itself: once `timeout` has
/// passed, the process group the child leads (started with [`own_process_group`]) is
/// killed. Dropping it first disarms it.
pub struct Deadline {
    fired: std::sync::Arc<std::sync::atomic::AtomicBool>,
    stop: Option<std::sync::mpsc::Sender<()>>,
    watcher: Option<std::thread::JoinHandle<()>>,
}

impl Deadline {
    pub fn arm(child: &std::process::Child, timeout: std::time::Duration) -> Self {
        let fired = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let pid = child.id();
        let flag = fired.clone();
        let watcher = std::thread::spawn(move || {
            if let Err(std::sync::mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(timeout) {
                flag.store(true, std::sync::atomic::Ordering::SeqCst);
                #[cfg(unix)]
                if let Ok(pid) = i32::try_from(pid) {
                    // SAFETY: plain kill(2) on the group the child leads.
                    unsafe {
                        libc::kill(-pid, libc::SIGKILL);
                    }
                }
                #[cfg(not(unix))]
                let _ = pid;
            }
        });
        Self {
            fired,
            stop: Some(stop),
            watcher: Some(watcher),
        }
    }

    /// Whether the deadline passed and the child was killed.
    pub fn fired(&self) -> bool {
        self.fired.load(std::sync::atomic::Ordering::SeqCst)
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}

/// [`git_cmd`] for tokio.
pub fn async_git_cmd() -> tokio::process::Command {
    async_cmd("git", ChildRoute::Git)
}

/// A program Kronn runs for itself (installer, system probe): the base
/// allow-list only.
pub fn tool_cmd<S: AsRef<OsStr>>(program: S) -> tokio::process::Command {
    async_cmd(program, ChildRoute::Tool)
}

/// [`tool_cmd`] for a `std::process::Command`.
pub fn sync_tool_cmd<S: AsRef<OsStr>>(program: S) -> std::process::Command {
    sync_cmd(program, ChildRoute::Tool)
}

/// A CLI asked for its version or its models: its agent's route, so it
/// reads its own login (home, XDG and its config directories), minus every
/// credential it would otherwise inherit (provider keys, GitHub variables,
/// secret-looking names): a probe is not a configured launch. It starts in
/// the temporary directory, never in a repository.
pub fn discovery_cmd<S: AsRef<OsStr>>(
    program: S,
    family: crate::core::child_env::AgentFamily,
) -> tokio::process::Command {
    let mut cmd = async_cmd(program, ChildRoute::Agent(family));
    crate::core::child_env::drop_credentials(cmd.as_std_mut());
    cmd.current_dir(std::env::temp_dir());
    cmd
}

/// Why a process inherits the backend's environment instead of a route's:
/// the only declared exception of the design note (§9). The test
/// `full_env_cmd_sites_are_exactly_the_declared_exceptions` lists its call
/// sites in both crates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullEnvReason {
    /// The desktop app relaunching itself: it keeps its own environment but
    /// the forbidden names (the caller hands the key override back).
    SelfRestart,
}

/// A process that inherits the backend's environment minus the forbidden
/// names, for a declared [`FullEnvReason`] only.
pub fn full_env_sync_cmd<S: AsRef<OsStr>>(
    program: S,
    reason: FullEnvReason,
) -> std::process::Command {
    let FullEnvReason::SelfRestart = reason;
    let mut cmd = raw_sync(program.as_ref());
    // Kronn relaunched gets back what the desktop withheld.
    cmd.envs(crate::core::child_env::withheld_variables());
    for name in crate::core::child_env::FORBIDDEN {
        cmd.env_remove(name);
    }
    cmd
}

/// The system opener (`open`, `xdg-open`, `start`) for `target`, with the
/// base allow-list only. The `open` crate's own spawning entry points are
/// refused by clippy; its commands are taken here and rebuilt.
#[allow(clippy::disallowed_methods)] // open::commands: each command is isolated below
pub fn open_in_system<T: AsRef<OsStr>>(target: T) -> std::io::Result<()> {
    let mut last = Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "no system opener",
    ));
    for command in open::commands(target) {
        let mut command = rebuild_for_tool(command);
        command
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        last = match command.status() {
            Ok(status) if status.success() => return Ok(()),
            Ok(status) => Err(std::io::Error::other(format!(
                "opener exited with {status}"
            ))),
            Err(error) => Err(error),
        };
    }
    last
}

/// The opener command `open::commands` built, isolated with the Tool route.
fn rebuild_for_tool(mut command: std::process::Command) -> std::process::Command {
    crate::core::child_env::isolate(&mut command, ChildRoute::Tool);
    command
}

/// Whether [`REAL_SANDBOX_ENV`] is `1`.
pub fn real_sandbox_opted_in() -> bool {
    crate::core::child_env::var(REAL_SANDBOX_ENV).is_ok_and(|value| value == "1")
}

/// A test that needs the host's OS sandbox, or a program it runs under it, and
/// lacks it: skipped, or failed under [`REAL_SANDBOX_ENV`] so that CI never
/// takes a skip for a proof (KT-2274).
#[cfg(any(test, feature = "test-support"))]
#[track_caller]
pub fn skip_without_real_sandbox(missing: &str) {
    if real_sandbox_opted_in() {
        panic!("{REAL_SANDBOX_ENV}=1 requires the host's OS sandbox, but {missing}");
    }
    eprintln!("skipped: {missing}");
}

/// Test support: a committed repository and a program that leaves a marker
/// when anything runs it, as a filter, hook or monitor an agent declares would.
#[cfg(any(test, feature = "test-support"))]
pub mod hostile_git {
    use std::path::{Path, PathBuf};

    /// Keep a fixture's canonical path for assertions, but pass a spelling
    /// that Git for Windows accepts to either form of worktree add.
    pub fn fixture_args<'a>(args: &'a [&'a str]) -> impl Iterator<Item = std::ffi::OsString> + 'a {
        let add = args.starts_with(&["worktree", "add"]);
        args.iter().map(move |&arg| {
            if add && arg.starts_with(r"\\?\") {
                crate::core::lane_git::without_verbatim_prefix(arg.into()).into_os_string()
            } else {
                arg.into()
            }
        })
    }

    #[test]
    fn fixture_worktree_args_preserve_refs_and_other_commands() {
        let path = r"\\?\C:\lane space";
        let args = ["worktree", "add", "-q", "--detach", path, "HEAD"];
        assert_eq!(
            fixture_args(&args).collect::<Vec<_>>(),
            [
                "worktree",
                "add",
                "-q",
                "--detach",
                r"C:\lane space",
                "HEAD"
            ]
        );
        assert_eq!(fixture_args(&["show", path]).last().unwrap(), path);
    }

    /// `git` for a fixture (identity set, no signing); panics on failure.
    pub fn git(dir: &Path, args: &[&str]) -> String {
        let out = super::git_cmd()
            .args([
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@example.invalid",
            ])
            .args(["-c", "commit.gpgsign=false", "-C"])
            .arg(dir)
            .args(fixture_args(args))
            .output()
            .expect("git runs");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A repository holding `a.txt`, committed.
    pub fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(dir.path().join("a.txt"), "a\n").unwrap();
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "initial"]);
        dir
    }

    /// A worktree of `repo` where Kronn puts a worker's (`.kronn/worktrees/lane`).
    pub fn managed_worktree(repo: &Path) -> PathBuf {
        // Return the same path Git registers and the lane readers report.
        let worktree = crate::core::lane_git::without_verbatim_prefix(repo.canonicalize().unwrap())
            .join(".kronn/worktrees/lane");
        std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
        let path = worktree.to_str().unwrap();
        git(repo, &["worktree", "add", "-q", "-b", "lane", path]);
        worktree
    }

    /// An executable under `<dir>/.git` that creates the returned marker and
    /// passes its input through: `(program path, marker path)`.
    #[cfg(unix)]
    pub fn marker_program(dir: &Path) -> (String, PathBuf) {
        use std::os::unix::fs::PermissionsExt;
        let marker = dir.join(".git/program-ran");
        let program = dir.join(".git/program.sh");
        std::fs::write(
            &program,
            format!("#!/bin/sh\ntouch '{}'\ncat\n", marker.display()),
        )
        .unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        (program.to_str().unwrap().to_string(), marker)
    }

    /// Whether the git Kronn runs is `release` or later; an older one skips the test that
    /// needs it, saying why (KT-2449). A release `git --version` does not give fails the test.
    pub fn at_least(release: (u32, u32), needs: &str) -> bool {
        found_at_least(super::git_release(), release, needs)
    }

    pub(super) fn found_at_least(
        found: Option<(u32, u32)>,
        release: (u32, u32),
        needs: &str,
    ) -> bool {
        let (major, minor) = release;
        let Some(found) = found else {
            panic!("`git --version` gave no release: {needs} needs git {major}.{minor}");
        };
        let new_enough = found >= release;
        if !new_enough {
            eprintln!("skipped: {needs} needs git {major}.{minor} or later, found {found:?}");
        }
        new_enough
    }

    /// Appends raw bytes to the repository's own configuration.
    pub fn append_config(dir: &Path, bytes: &[u8]) {
        use std::io::Write;
        std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join(".git/config"))
            .unwrap()
            .write_all(bytes)
            .unwrap();
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[cfg(unix)] // a POSIX shell echoes stdin and exits with a chosen status
    #[test]
    fn bounded_output_drains_both_streams_even_on_failure() {
        let payload = vec![b'x'; 256 * 1024];
        let mut cmd = sync_tool_cmd("sh");
        cmd.args(["-c", "cat; printf finished >&2; exit 7"]);
        let BoundedOutput::Exited(output) =
            run_bounded_output(&mut cmd, &payload, std::time::Duration::from_secs(30)).unwrap()
        else {
            panic!("the child should have exited");
        };
        assert_eq!(output.status.code(), Some(7));
        assert_eq!(output.stdout, payload);
        assert_eq!(output.stderr, b"finished");
    }

    #[cfg(unix)] // POSIX shell redirection, background processes and process groups
    #[test]
    fn bounded_output_requires_both_eof_and_child_exit() {
        for script in ["exec 1>&- 2>&-; exec sleep 60", "sleep 60 & exit 0"] {
            let mut cmd = sync_tool_cmd("sh");
            cmd.args(["-c", script]);
            assert!(
                matches!(
                    run_bounded_output(&mut cmd, &[], std::time::Duration::from_millis(250))
                        .unwrap(),
                    BoundedOutput::TimedOut
                ),
                "{script}"
            );
        }
    }

    /// KT-2449 — the release is read from each form `git --version` takes, its first line only,
    /// and never from a failed run.
    #[test]
    fn the_git_release_is_read_from_each_version_line() {
        for (line, release) in [
            ("git version 2.47.3\n", Some((2, 47))),
            ("git version 2.43.0\n", Some((2, 43))),
            ("git version 2.53.0\n", Some((2, 53))),
            ("git version 2.48.0.rc0\n", Some((2, 48))),
            ("git version 2.54.0 (Apple Git-157)", Some((2, 54))),
            ("git version 2.39.5 (Apple Git-154)\n", Some((2, 39))),
            ("git version 2.45.1.windows.1", Some((2, 45))),
            ("git version 2.48.1.vfs.0.0", Some((2, 48))),
            ("git version 3.0", Some((3, 0))),
            ("git version 3.0\nextra", Some((3, 0))),
            ("warning: x\ngit version 2.48.0", None),
            ("version 2.48.0", None),
            ("git version two", None),
            ("", None),
        ] {
            assert_eq!(release_of(true, line), release, "{line}");
        }
        assert_eq!(release_of(false, "git version 2.48.0\n"), None);
    }

    /// KT-2449 — a `git --version` that failed is asked again; a known release is kept.
    #[test]
    fn an_unknown_git_release_is_asked_again_and_a_known_one_kept() {
        let kept = std::sync::OnceLock::new();
        assert_eq!(kept_release(&kept, || None), None);
        assert_eq!(kept_release(&kept, || Some((2, 53))), Some((2, 53)));
        assert_eq!(kept_release(&kept, || unreachable!("kept")), Some((2, 53)));
    }

    /// KT-2449 — a test gated on a git release fails when `git --version` gives none, instead
    /// of passing without running; an older git skips it.
    #[test]
    fn a_git_release_gate_fails_on_an_unknown_release() {
        use hostile_git::found_at_least;
        assert!(found_at_least(Some((2, 53)), (2, 45), "reftable"));
        assert!(!found_at_least(Some((2, 43)), (2, 45), "reftable"));
        let unknown = std::panic::catch_unwind(|| found_at_least(None, (2, 45), "reftable"));
        assert!(unknown.is_err());
    }

    /// KT-2378 — a group kill never reaches group 0 (the backend's own group),
    /// group 1 (every process) nor the backend's own group by its number.
    #[cfg(unix)] // process groups are POSIX
    #[test]
    fn a_group_kill_refuses_every_group_but_a_childs_own() {
        let own = 4_242;
        for refused in [0, 1, 4_242, u32::MAX] {
            assert_eq!(group_to_kill(refused, own), None, "{refused}");
        }
        assert_eq!(group_to_kill(4_243, own), Some(4_243));
    }

    #[tokio::test]
    #[cfg(unix)] // run the Windows fallback against a real POSIX sleep process
    async fn a_missing_tree_command_falls_back_without_reusing_a_reaped_pid() {
        let dir = tempfile::tempdir().unwrap();
        let mut child = tool_cmd("sleep")
            .arg("30")
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let mut requested = None;
        stop_windows_tree_with(&mut child, |id| {
            requested = Some(id);
            sync_tool_cmd(dir.path().join("missing"))
        })
        .await
        .unwrap();
        assert_eq!(requested, Some(pid));
        assert!(child.id().is_none());
        stop_windows_tree_with(&mut child, |_| panic!("already reaped"))
            .await
            .unwrap();
    }

    /// KT-2396 — Windows stops an agent with its whole tree, through the
    /// program Windows has, never a `kill` it lacks.
    #[test]
    fn the_windows_stop_ends_the_whole_tree_with_taskkill() {
        let stop = taskkill_tree(4_242);
        let program = std::path::Path::new(stop.get_program())
            .file_stem()
            .unwrap();
        assert!(program.eq_ignore_ascii_case("taskkill"), "{program:?}");
        assert_eq!(
            stop.get_args().collect::<Vec<_>>(),
            ["/PID", "4242", "/T", "/F"]
        );
    }

    /// KT-1595 round 12: a driver whose name is not UTF-8 is turned off by its
    /// exact bytes; a lossy name would turn off another driver and let it run.
    #[cfg(unix)] // runs a `#!/bin/sh` fixture named with non-UTF-8 bytes
    #[test]
    fn a_driver_named_with_bytes_that_are_not_utf8_never_runs() {
        use hostile_git::{append_config, git, marker_program, repo};
        let dir = repo();
        let (program, marker) = marker_program(dir.path());
        let mut config = b"[filter \"\xff\"]\n\tclean = ".to_vec();
        config.extend_from_slice(program.as_bytes());
        config.extend_from_slice(b"\n");
        append_config(dir.path(), &config);
        std::fs::create_dir_all(dir.path().join(".git/info")).unwrap();
        std::fs::write(
            dir.path().join(".git/info/attributes"),
            b"a.txt filter=\xff\n",
        )
        .unwrap();
        // Same size, other bytes: git must read the file to see the change.
        std::fs::write(dir.path().join("a.txt"), "A\n").unwrap();
        let status = agent_git_output(dir.path(), &["status", "--porcelain"], &[]);
        assert!(status.is_some(), "the hardened status runs");
        assert!(
            !marker.exists(),
            "the driver named with non-UTF-8 bytes ran"
        );
        // The fixture is live: plain git runs that very driver.
        git(dir.path(), &["status", "--porcelain"]);
        assert!(marker.exists(), "plain git must run the fixture's driver");
    }

    /// KT-1595 round 12: a configuration declaring more drivers than any real
    /// one is refused (nothing runs) instead of costing a quadratic pass and an
    /// environment past the system's limit; one filter (Git LFS) is served.
    #[test]
    fn a_configuration_declaring_more_drivers_than_any_real_one_runs_nothing() {
        use hostile_git::{append_config, repo};
        let dir = repo();
        append_config(dir.path(), b"[filter \"lfs\"]\n\tclean = x\n\tsmudge = x\n");
        assert!(agent_touched_git_cmd(dir.path()).is_some());
        let mut many = String::new();
        for n in 0..=AGENT_GIT_MAX_OFF / 4 {
            many.push_str(&format!("[filter \"f{n}\"]\n\tclean = x\n"));
        }
        append_config(dir.path(), many.as_bytes());
        assert!(agent_touched_git_cmd(dir.path()).is_none());
    }

    /// KT-1595 round 13: any git call that ran out of time (a FIFO `.gitignore`
    /// blocks `check-ignore`) is waited for once; the next call on that checkout
    /// is refused at once.
    #[cfg(unix)] // makes a FIFO through libc
    #[test]
    fn a_git_call_that_ran_out_of_time_is_not_waited_for_again() {
        use hostile_git::repo;
        use std::os::unix::ffi::OsStrExt;
        use std::time::{Duration, Instant};
        let dir = repo();
        let ignore = dir.path().join(".gitignore");
        let path = std::ffi::CString::new(ignore.as_os_str().as_bytes()).unwrap();
        // SAFETY: mkfifo(3) on a NUL-terminated path inside the test's folder.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let wait = Duration::from_millis(300);
        let started = Instant::now();
        let first =
            agent_git_output_within(dir.path(), &["check-ignore", "-q", "--", "x"], &[], wait);
        assert!(first.is_none());
        assert!(started.elapsed() >= wait);
        let again = Instant::now();
        assert!(agent_git_output(dir.path(), &["check-ignore", "-q", "--", "x"], &[]).is_none());
        assert!(
            again.elapsed() < Duration::from_secs(5),
            "the second call waited again: {:?}",
            again.elapsed()
        );
    }

    /// KT-2278 round 3: the lane entry points key the memo on the lane's canonical work
    /// tree, so any spelling of a checkout that blocked git runs nothing.
    #[test]
    fn a_lane_entry_point_honours_the_memo_under_any_spelling_of_the_checkout() {
        use crate::core::lane_git::{git_output_without_drivers, LaneGit};
        let dir = hostile_git::repo();
        let lane = LaneGit::resolve(dir.path()).unwrap();
        let head = ["rev-parse", "HEAD"];
        assert!(lane_output_without_drivers(&lane, &head, &[]).is_some());
        remember_git_timeout(lane.work_dir());
        assert!(git_output_without_drivers(&dir.path().join("."), &head, &[]).is_none());
        #[cfg(unix)]
        {
            let link = tempfile::tempdir().unwrap();
            let alias = link.path().join("alias");
            std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
            assert!(git_output_without_drivers(&alias, &head, &[]).is_none());
        }
        CONFIG_TIMED_OUT
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(lane.work_dir());
        assert!(git_output_without_drivers(&dir.path().join("."), &head, &[]).is_some());
    }

    /// KT-1595 round 15: a `diff` blocked by an attributes file that is a FIFO
    /// is waited for once; the next call on that checkout is refused at once.
    #[cfg(unix)] // makes a FIFO through libc
    #[test]
    fn a_diff_blocked_by_a_fifo_is_not_waited_for_again() {
        use hostile_git::{git, repo};
        use std::os::unix::ffi::OsStrExt;
        use std::time::{Duration, Instant};
        let dir = repo();
        std::fs::write(dir.path().join("a.txt"), "b\n").unwrap();
        git(dir.path(), &["commit", "-q", "-am", "b"]);
        let attributes = dir.path().join(".gitattributes");
        let path = std::ffi::CString::new(attributes.as_os_str().as_bytes()).unwrap();
        // SAFETY: mkfifo(3) on a NUL-terminated path inside the test's folder.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        let diff = ["diff", "--unified=0", "HEAD~", "HEAD", "--", "a.txt"];
        let wait = Duration::from_millis(300);
        assert!(agent_git_output_within(dir.path(), &diff, &[], wait).is_none());
        let again = Instant::now();
        assert!(agent_git_output(dir.path(), &diff, &[]).is_none());
        assert!(
            again.elapsed() < Duration::from_secs(5),
            "the second diff waited again: {:?}",
            again.elapsed()
        );
    }

    /// KT-1595 round 14: a slow but legitimate call (a `status` on a huge
    /// repository) never turns git off for the quick queries other callers
    /// rely on; only a blocked attribute or ignore read does.
    #[test]
    fn a_slow_status_never_turns_git_off_for_other_queries() {
        use hostile_git::repo;
        let dir = repo();
        let slow = agent_git_output_within(
            dir.path(),
            &["status"],
            &[],
            std::time::Duration::from_nanos(1),
        );
        assert!(slow.is_none());
        assert!(
            agent_git_output(
                dir.path(),
                &["ls-files", "--error-unmatch", "--", "a.txt"],
                &[]
            )
            .is_some(),
            "a slow status turned git off for the checkout"
        );
    }

    /// KT-1595 round 13: a driver configured in a SUBMODULE's own config never
    /// runs through a git call on the superproject.
    #[cfg(unix)] // runs a `#!/bin/sh` fixture as a program
    #[test]
    fn a_submodule_driver_never_runs_through_the_superproject() {
        use hostile_git::{git, marker_program, repo};
        let sub = repo();
        let dir = repo();
        git(
            dir.path(),
            &[
                "-c",
                "protocol.file.allow=always",
                "submodule",
                "add",
                "-q",
                sub.path().to_str().unwrap(),
                "sub",
            ],
        );
        git(dir.path(), &["commit", "-q", "-m", "sub"]);
        let base = git(dir.path(), &["rev-parse", "HEAD"]);
        let (program, marker) = marker_program(dir.path());
        let sub_git = dir.path().join(".git/modules/sub");
        git(&sub_git, &["config", "filter.evil.clean", &program]);
        std::fs::write(dir.path().join("sub/.gitattributes"), "* filter=evil\n").unwrap();
        // Same size, other bytes: git must read the file to see the change.
        std::fs::write(dir.path().join("sub/a.txt"), "A\n").unwrap();
        let diff = agent_git_output(
            dir.path(),
            &[
                "diff",
                "--unified=0",
                "--no-ext-diff",
                "--no-textconv",
                &base,
                "--",
                "sub",
            ],
            &[],
        );
        assert!(diff.is_some());
        assert!(!marker.exists(), "the submodule's filter ran");
        // The fixture is live: plain git runs that very driver.
        git(dir.path(), &["diff", &base, "--", "sub"]);
        assert!(marker.exists(), "plain git must run the submodule's filter");
    }

    /// KT-1595 round 12: a configuration that blocks git (an include on a FIFO)
    /// costs one bounded wait; the next git call on that checkout is refused
    /// at once instead of waiting again.
    #[cfg(unix)] // makes a FIFO through libc
    #[test]
    fn a_configuration_listing_that_ran_out_of_time_is_not_waited_for_again() {
        use hostile_git::{git, repo};
        use std::os::unix::ffi::OsStrExt;
        use std::time::{Duration, Instant};
        let dir = repo();
        let fifo = dir.path().join(".git/blocking.cfg");
        let path = std::ffi::CString::new(fifo.as_os_str().as_bytes()).unwrap();
        // SAFETY: mkfifo(3) on a NUL-terminated path inside the test's folder.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
        git(
            dir.path(),
            &["config", "include.path", fifo.to_str().unwrap()],
        );
        let wait = Duration::from_millis(300);
        let started = Instant::now();
        assert!(agent_touched_git_cmd_within(dir.path(), wait).is_none());
        assert!(started.elapsed() >= wait);
        let again = Instant::now();
        assert!(agent_touched_git_cmd(dir.path()).is_none());
        assert!(
            again.elapsed() < Duration::from_secs(5),
            "the second call waited again: {:?}",
            again.elapsed()
        );
    }

    /// A program present on every host and under no directory a test controls:
    /// what stands for "a CLI the developer installed" (KT-1189).
    fn machine_program() -> &'static str {
        if cfg!(windows) {
            r"C:\Windows\System32\cmd.exe"
        } else {
            "/bin/ls"
        }
    }

    /// KT-1633: the priority launcher execs the program, so the child Kronn
    /// holds (the one it kills, with its process group) IS the program.
    #[cfg(unix)] // spawns `sh -c 'echo $$'` under the POSIX priority launcher
    #[tokio::test]
    #[serial_test::serial(background_launcher)]
    async fn a_background_spawn_runs_the_program_in_the_launchers_own_process() {
        // Ask the host first, as boot does: a sandbox that refuses the launcher
        // leaves the program unwrapped, and there is nothing to exec.
        background_priority::check_launcher_blocking();
        let plan = background_priority::plan_here(Priority::Background);
        if plan.launcher.is_none() {
            eprintln!("skipped: this host does not let a process lower its own priority");
            return;
        }
        let shell = which::which("sh").expect("a POSIX shell on PATH");
        let mut cmd = async_cmd_planned(shell.as_os_str(), ChildRoute::Tool, plan);
        cmd.args(["-c", "echo $$"]);
        cmd.stdout(std::process::Stdio::piped());
        let child = cmd.spawn().expect("spawn");
        let spawned = child.id().expect("a running child has an id");
        let output = child.wait_with_output().await.expect("wait");
        assert!(output.status.success(), "{output:?}");
        let reported: u32 = String::from_utf8_lossy(&output.stdout)
            .trim()
            .parse()
            .expect("the shell prints its pid");
        assert_eq!(
            reported, spawned,
            "the launcher must exec the program, not fork it: a kill of the child's group would miss it"
        );
    }

    #[test]
    fn async_cmd_creates_command() {
        let cmd = tool_cmd("echo");
        // Just verify it doesn't panic — creation_flags is Windows-only
        drop(cmd);
    }

    /// KT-1744 — the package is not its own dev-dependency: that made every
    /// `cargo test --lib` compile the library twice (once with a feature for the
    /// integration binary, once as the unit-test binary), 8 min 25 s of a 32 min
    /// 56 s warm-up. The integration binary arms the real-agent guard with a call,
    /// so no cargo feature is needed.
    #[test]
    fn the_package_is_not_its_own_dev_dependency() {
        let manifest =
            std::fs::read_to_string(format!("{}/Cargo.toml", crate::BACKEND_DIR)).unwrap();
        let dev = manifest
            .split("[dev-dependencies]")
            .nth(1)
            .expect("dev-dependencies table");
        let dev = dev.split("\n[").next().unwrap();
        assert!(
            !dev.lines()
                .any(|line| line.trim_start().starts_with("kronn ")
                    || line.trim_start().starts_with("kronn=")),
            "the package depends on itself: {dev}"
        );
        let features = manifest
            .split("\n[features]")
            .nth(1)
            .expect("features table");
        let features = features.split("\n[").next().unwrap();
        assert!(
            !features.contains("test-support"),
            "no cargo feature of the package arms the guard any more"
        );
    }

    /// KT-1744 — the guard is armed by one call, made by `tests/it.rs` and by no
    /// code Kronn ships: nothing under `src/` (the library and the binary) calls it,
    /// and no environment variable arms it in any build, so a user who exports
    /// the old `KRONN_TEST_NO_REAL_AGENTS` changes nothing.
    #[test]
    fn nothing_that_ships_arms_the_real_agent_guard() {
        fn walk(dir: &std::path::Path, hits: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path, hits);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    for needle in [
                        "arm_real_agent_guard_for_tests(",
                        "KRONN_TEST_NO_REAL_AGENTS",
                    ] {
                        let calls = text.matches(needle).count();
                        // This file names both once or twice: its definition and docs.
                        if calls > 0 && !path.ends_with("core/cmd.rs") {
                            hits.push(format!("{}: {needle}", path.display()));
                        }
                    }
                }
            }
        }
        let mut hits = Vec::new();
        walk(
            &std::path::Path::new(crate::BACKEND_DIR).join("src"),
            &mut hits,
        );
        assert!(hits.is_empty(), "{hits:?}");
        assert!(!real_agent_guard_armed(), "armed by nothing in a unit test");
    }

    /// KT-1189: a program resolved outside the directories a test controls is
    /// the machine's. `machine_program()` stands for "a CLI the developer installed":
    /// present on every host, never under the temporary directory.
    #[test]
    fn a_machine_program_on_an_agent_route_is_a_real_agent() {
        use crate::core::child_env::AgentFamily;
        use real_agent_guard::{is_machine_agent, real_agent_binary};
        let sh = std::ffi::OsStr::new(machine_program());
        // A route that belongs to an agent makes any program an agent launch…
        assert!(real_agent_binary(sh, ChildRoute::Agent(AgentFamily::Claude), None).is_some());
        // …except a plain shell, the stand-in tests give an agent route…
        let shell = std::ffi::OsStr::new("/bin/sh");
        assert!(real_agent_binary(shell, ChildRoute::Agent(AgentFamily::Copilot), None).is_none());
        // …a Tool or Git route does not…
        assert!(real_agent_binary(sh, ChildRoute::Tool, None).is_none());
        assert!(real_agent_binary(sh, ChildRoute::Git, None).is_none());
        // …and neither does an agent route nothing is known about.
        assert!(real_agent_binary(sh, ChildRoute::Agent(AgentFamily::Other), None).is_none());
        // By name: a CLI of the machine is hidden from detection, a stub is not.
        assert!(is_machine_agent("claude", machine_program()));
        assert!(is_machine_agent("vibe", machine_program()));
        assert!(!is_machine_agent("git", machine_program()));
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("claude");
        std::fs::write(&stub, "#!/bin/sh\n").unwrap();
        assert!(!is_machine_agent("claude", stub.to_str().unwrap()));
    }

    /// KT-1189: the guard itself. Launching a real agent binary from a test
    /// panics with the offending path, whichever builder is used.
    #[test]
    fn a_test_cannot_start_a_real_agent_binary() {
        use crate::core::child_env::AgentFamily;
        let before = real_agent_guard::refused().len();
        let route = ChildRoute::Agent(AgentFamily::Copilot);
        let refused_async = std::panic::catch_unwind(|| {
            let _ = async_cmd(machine_program(), route);
        });
        let refused_sync = std::panic::catch_unwind(|| {
            let _ = sync_cmd(machine_program(), route);
        });
        let refused_discovery = std::panic::catch_unwind(|| {
            let _ = discovery_cmd(machine_program(), AgentFamily::Vibe);
        });
        assert!(refused_async.is_err() && refused_sync.is_err() && refused_discovery.is_err());
        let refused = real_agent_guard::refused();
        assert!(refused.len() >= before + 3, "each refusal is recorded");
        assert!(refused
            .iter()
            .any(|m| m.contains(machine_program()) && m.contains("KT-1189")));
    }

    /// KT-1495: the live vault probe opens the guard only with the gate at `1`
    /// **and** from a `live_vault_probe_*` test. The probe without the gate,
    /// any other test with it, and a gate that is not exactly `1` stay refused.
    #[test]
    fn only_a_gated_live_vault_probe_may_open_the_guard() {
        use real_agent_guard::live_probe_may_open;
        let probe = Some("agents::vault_probe_test::live_vault_probe_codex_read_only");
        assert!(live_probe_may_open(probe, Some("1")));
        assert!(!live_probe_may_open(probe, None));
        assert!(!live_probe_may_open(probe, Some("0")));
        assert!(!live_probe_may_open(probe, Some("true")));
        assert!(!live_probe_may_open(probe, Some("")));
        let other = Some("agents::runner_test::a_codex_launch");
        assert!(!live_probe_may_open(other, Some("1")));
        assert!(!live_probe_may_open(Some("main"), Some("1")));
        assert!(!live_probe_may_open(None, Some("1")));
    }

    /// KT-1495: without the gate, a thread named like a probe holds no
    /// allowance and the guard still refuses a real agent binary. Reverting the
    /// gate check in `live_probe_may_open` fails it.
    #[test]
    fn a_probe_named_test_without_the_gate_still_cannot_start_a_real_agent() {
        use crate::core::child_env::AgentFamily;
        use real_agent_guard::allow_live_probe_for;
        let name = "live_vault_probe_without_the_gate";
        let (no_allowance, refused) = std::thread::Builder::new()
            .name(name.to_string())
            .spawn(move || {
                let allowance = allow_live_probe_for(std::thread::current().name(), None);
                let refused = std::panic::catch_unwind(|| {
                    let _ = sync_cmd(machine_program(), ChildRoute::Agent(AgentFamily::Codex));
                });
                (allowance.is_none(), refused.is_err())
            })
            .unwrap()
            .join()
            .unwrap();
        assert!(no_allowance, "no allowance without the gate");
        assert!(refused, "the real agent binary is still refused");
        assert!(real_agents_forbidden(), "the guard stays armed");
    }

    /// KT-1495: the allowance is held by a gated probe only, opens the guard
    /// for the real binary while held, and the guard is armed again once it
    /// drops. Runs on a thread of its own: the allowance is process-wide.
    #[test]
    fn the_live_probe_allowance_is_scoped_to_its_holder() {
        use crate::core::child_env::AgentFamily;
        use real_agent_guard::{allow_live_probe, allow_live_probe_for, live_probe_open};
        // This test's own name is not a probe's: nothing to hold, gate or not.
        assert!(allow_live_probe().is_none());
        assert!(allow_live_probe_for(std::thread::current().name(), Some("1")).is_none());
        assert!(!live_probe_open() && real_agents_forbidden());
        let held = allow_live_probe_for(Some("live_vault_probe_scoped"), Some("1"));
        assert!(held.is_some() && live_probe_open() && !real_agents_forbidden());
        // While held, the real binary starts on an agent route.
        let _ = sync_cmd(machine_program(), ChildRoute::Agent(AgentFamily::Codex));
        drop(held);
        assert!(!live_probe_open() && real_agents_forbidden());
        let refused = std::panic::catch_unwind(|| {
            let _ = sync_cmd(machine_program(), ChildRoute::Agent(AgentFamily::Codex));
        });
        assert!(refused.is_err(), "refused again after the allowance drops");
    }

    /// KT-1189: a stub the test wrote under the temporary directory is a
    /// program the test controls: it starts, on an agent route too.
    #[cfg(unix)] // asserts POSIX mode bits, which Windows does not have; runs a POSIX shell script fixture
    #[tokio::test]
    async fn a_stub_agent_in_the_temporary_directory_starts() {
        use crate::core::child_env::AgentFamily;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("claude");
        std::fs::write(&stub, "#!/bin/sh\necho stub 1.0\n").unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let output = discovery_cmd(&stub, AgentFamily::Claude)
            .output()
            .await
            .unwrap();
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "stub 1.0");
    }

    /// A repository hook runs inside git's process: it never sees a variable
    /// outside the git allow-list (synthetic sentinels, no real secret).
    #[cfg(unix)] // asserts POSIX mode bits, which Windows does not have; runs a POSIX shell script fixture
    #[test]
    fn a_git_hook_runs_without_the_backend_environment() {
        use std::os::unix::fs::PermissionsExt;
        let repo = tempfile::tempdir().unwrap();
        // Also in the real process environment: without the policy, git would
        // inherit it from there. A name nothing else in the suite reads.
        crate::core::child_env::set_var("KRONN_HOOK_SENTINEL_API_KEY", "sentinel-real-env");
        let git = |args: &[&str]| {
            let output = crate::core::child_env::with_parent_env(
                &[
                    ("PATH", "/usr/bin:/bin:/usr/local/bin:/opt/homebrew/bin"),
                    ("HOME", repo.path().to_str().unwrap()),
                    ("GIT_AUTHOR_NAME", "Fixture"),
                    ("GIT_AUTHOR_EMAIL", "fixture@example.invalid"),
                    ("GIT_COMMITTER_NAME", "Fixture"),
                    ("GIT_COMMITTER_EMAIL", "fixture@example.invalid"),
                    ("KRONN_AUTH_TOKEN", "sentinel-admin"),
                    ("KRONN_ENCRYPTION_KEK", "sentinel-kek"),
                    ("ANTHROPIC_API_KEY", "sentinel-provider"),
                    ("GH_TOKEN", "sentinel-github"),
                    ("GIT_DIR", "/sentinel/elsewhere"),
                ],
                || git_cmd().args(args).current_dir(repo.path()).output(),
            )
            .unwrap();
            assert!(
                output.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        };
        git(&["init", "-q"]);
        let hook = repo.path().join(".git/hooks/pre-commit");
        std::fs::write(
            &hook,
            "#!/bin/sh\nfor v in KRONN_HOOK_SENTINEL_API_KEY KRONN_AUTH_TOKEN KRONN_ENCRYPTION_KEK ANTHROPIC_API_KEY GH_TOKEN; do\n  eval \"val=\\${$v-}\"\n  if [ -n \"$val\" ]; then echo \"$v leaked\" >&2; exit 1; fi\ndone\n",
        )
        .unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(repo.path().join("f.txt"), "x").unwrap();
        git(&["add", "f.txt"]);
        git(&["commit", "-q", "-m", "fixture"]);
        crate::core::child_env::remove_var("KRONN_HOOK_SENTINEL_API_KEY");
    }

    /// A program Kronn runs for itself gets the base allow-list only.
    #[cfg(unix)]
    // dumps the child environment with probe::env_dumping_program, a #!/bin/sh script made executable through unix mode bits
    #[tokio::test]
    async fn a_tool_command_runs_without_the_backend_environment() {
        use crate::core::child_env::probe;
        probe::plant_real_sentinel();
        let dir = tempfile::tempdir().unwrap();
        let out_async = probe::env_dumping_program(dir.path(), "kronn-tool");
        let path = format!("{}:/usr/bin:/bin", dir.path().display());
        let home = dir.path().to_str().unwrap();
        let (mut async_command, mut sync_command) = probe::with_secret_parent(&path, home, || {
            (tool_cmd("kronn-tool"), sync_tool_cmd("kronn-tool"))
        });
        probe::assert_built_without_secrets(async_command.as_std(), &path, &[]);
        probe::assert_built_without_secrets(&sync_command, &path, &[]);
        assert!(async_command.status().await.unwrap().success());
        let recorded = probe::read_dump(&out_async);
        probe::assert_dump_without_secrets(&recorded, &[]);
        assert_eq!(recorded.get("HOME").map(String::as_str), Some(home));
        std::fs::remove_file(&out_async).unwrap();
        assert!(sync_command.status().unwrap().success());
        probe::assert_dump_without_secrets(&probe::read_dump(&out_async), &[]);
    }

    /// The system opener is started with the Tool environment, every
    /// candidate the platform has (B3-11).
    #[test]
    fn the_system_opener_gets_no_backend_secret() {
        use crate::core::child_env::probe;
        let commands = probe::with_secret_parent("/usr/bin", "/home/u", || {
            open::commands("https://example.invalid")
                .into_iter()
                .map(rebuild_for_tool)
                .collect::<Vec<_>>()
        });
        assert!(!commands.is_empty());
        for command in &commands {
            probe::assert_built_without_secrets(command, "/usr/bin", &[]);
        }
    }

    /// Every Rust file of the backend (sources and integration tests) and of
    /// the desktop crate, as (`crate/relative/path`, text).
    fn rust_sources() -> Vec<(String, String)> {
        let backend = std::path::Path::new(crate::BACKEND_DIR);
        let roots = [
            ("backend/src", backend.join("src")),
            ("backend/tests", backend.join("tests")),
            ("desktop/src", backend.join("../desktop/src-tauri/src")),
        ];
        let mut files = Vec::new();
        for (label, root) in roots {
            assert!(root.is_dir(), "{} is missing", root.display());
            let mut stack = vec![root.clone()];
            while let Some(dir) = stack.pop() {
                for entry in std::fs::read_dir(&dir).unwrap() {
                    let path = entry.unwrap().path();
                    if path.is_dir() {
                        stack.push(path);
                    } else if path.extension().is_some_and(|ext| ext == "rs") {
                        let rel = path.strip_prefix(&root).unwrap().to_string_lossy();
                        files.push((
                            format!("{label}/{}", rel.replace('\\', "/")),
                            std::fs::read_to_string(&path).unwrap(),
                        ));
                    }
                }
            }
        }
        files
    }

    /// The one declared exception (Kronn relaunching itself) is the only
    /// process that inherits the environment, in either crate.
    #[test]
    fn full_env_cmd_sites_are_exactly_the_declared_exceptions() {
        let mut found: std::collections::BTreeMap<(String, String), usize> = Default::default();
        for (rel, text) in rust_sources() {
            if rel == "backend/src/core/cmd.rs" {
                continue;
            }
            for name in ["full_env_cmd", "full_env_sync_cmd"] {
                for (at, _) in text.match_indices(name) {
                    let after = &text[at + name.len()..];
                    if after.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_') {
                        continue; // a longer identifier
                    }
                    assert!(after.starts_with('('), "{rel}: {name} used as a value");
                    let reason_at = after
                        .find("FullEnvReason::")
                        .unwrap_or_else(|| panic!("{rel}: {name} without a FullEnvReason"));
                    let reason: String = after[reason_at + "FullEnvReason::".len()..]
                        .chars()
                        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                        .collect();
                    *found.entry((rel.clone(), reason)).or_default() += 1;
                }
            }
        }
        let expected = std::collections::BTreeMap::from([(
            ("desktop/src/main.rs".to_string(), "SelfRestart".to_string()),
            1,
        )]);
        assert_eq!(found, expected);
    }

    /// The places allowed to bypass clippy's spawn ban are exactly these.
    #[test]
    fn clippy_spawn_ban_bypasses_are_exactly_these() {
        let found: std::collections::BTreeMap<String, usize> = rust_sources()
            .into_iter()
            .map(|(rel, text)| {
                let count = source_bypasses(&text);
                (rel, count)
            })
            .filter(|(_, n)| *n > 0)
            .collect();
        let expected: std::collections::BTreeMap<String, usize> = [
            // test support only: the scripted agent of the ACP tests
            ("backend/src/access.rs", 1),
            ("backend/src/acp.rs", 1),
            // raw_async, raw_sync, open_in_system (open::commands, isolated)
            ("backend/src/core/cmd.rs", 3),
            // var, var_os, vars_os, set_var, remove_var,
            // take_process_environment_where: the live reads and writes;
            // the test fixtures of the spawn sites (`probe`)
            ("backend/src/core/process_env.rs", 7),
            // test support only: a test re-run alone in a copy of its binary
            // (in_own_process_with), and the fixture writer (write_executable)
            ("backend/src/core/test_mode.rs", 2),
            // test builds only: fixtures
            ("backend/src/lib.rs", 1),
            ("backend/src/runtime.rs", 1),
            ("backend/src/settings.rs", 1),
            ("backend/src/host.rs", 1),
            ("backend/src/repository.rs", 1),
            ("backend/src/layer1.rs", 1),
            ("backend/src/layer2.rs", 1),
            ("backend/src/layer3.rs", 1),
            ("backend/src/lanes.rs", 1),
            ("backend/src/portability.rs", 1),
            ("backend/src/federation.rs", 1),
            ("backend/src/git.rs", 1),
            ("backend/src/resources.rs", 1),
            ("backend/src/agent_runtime.rs", 1),
            ("backend/src/artifacts.rs", 1),
            ("backend/src/audit.rs", 1),
            ("backend/src/plugins.rs", 1),
            ("backend/src/rooms.rs", 1),
            ("backend/src/orchestration_tests.rs", 1),
            ("backend/src/agent_tests.rs", 1),
            ("backend/src/documents.rs", 1),
            ("backend/src/cards.rs", 1),
            ("backend/src/agent_toolbox.rs", 1),
            ("backend/src/discussion_turns.rs", 1),
            ("backend/src/project_folders.rs", 1),
            ("backend/src/audit_runs.rs", 1),
            ("backend/src/pinned_config.rs", 1),
            ("backend/src/task_journal.rs", 1),
            ("backend/src/workflow_steps.rs", 1),
            ("backend/src/agent_jobs.rs", 1),
            ("backend/src/task_orchestration.rs", 1),
            ("backend/src/workflow_engine.rs", 1),
            ("backend/tests/api_tests.rs", 1),
            // macOS test only: the helper process and the ps/pgrep/lsof probes
            ("backend/tests/power_guard_orphan.rs", 1),
            // test only: re-runs a state-owning test alone in a child of the same binary
            ("backend/tests/support/own_process.rs", 1),
        ]
        .into_iter()
        .map(|(file, n)| (file.to_string(), n))
        .collect();
        assert_eq!(found, expected);

        // Crate-wide overrides: manifests and Cargo configurations.
        let backend = std::path::Path::new(crate::BACKEND_DIR);
        for manifest in [
            backend.join("Cargo.toml"),
            backend.join("../desktop/src-tauri/Cargo.toml"),
        ] {
            let text = std::fs::read_to_string(&manifest).unwrap();
            for manifest in [
                "[lints]\nclippy = { all = \"allow\" }\n",
                "[ lints.clippy ]\nall = \"allow\"\n",
                "lints.clippy.all = \"allow\"\n[package]\nname = \"x\"\n",
                "[lints.clippy]\nall = { level = \"allow\", priority = -1 }\n",
                "[lints.clippy]\nstyle = \"force-warn\"\n",
            ] {
                assert!(manifest_lowers_lints(manifest), "{manifest}");
            }
            assert!(!manifest_lowers_lints(&text), "{}", manifest.display());
        }
        // Cargo reads `.cargo/config` from every parent of the crate.
        for dir in [
            backend.join(".."),
            backend.to_path_buf(),
            backend.join("../desktop"),
            backend.join("../desktop/src-tauri"),
        ] {
            for name in ["config.toml", "config"] {
                let file = dir.join(".cargo").join(name);
                if let Ok(text) = std::fs::read_to_string(&file) {
                    assert!(!config_lowers_lints(&text), "{}", file.display());
                }
            }
        }
    }

    /// Lints whose `allow` would silence the spawn ban: the lint, its old
    /// name, the groups holding it, and every warning.
    const SPAWN_BAN_LINTS: &[&str] = &[
        concat!("clippy::", "disallowed_methods"),
        concat!("clippy::", "disallowed_method"),
        concat!("clippy::", "style"),
        concat!("clippy::", "all"),
        "warnings",
    ];

    /// `allow`/`expect` lists (plain, inner, combined or under `cfg_attr`)
    /// naming one of [`SPAWN_BAN_LINTS`].
    fn source_bypasses(text: &str) -> usize {
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let mut count = 0;
        for opener in [concat!("allow", "("), concat!("expect", "(")] {
            for (start, _) in compact.match_indices(opener) {
                let rest = &compact[start + opener.len()..];
                let mut depth = 1usize;
                let end = rest
                    .char_indices()
                    .find(|(_, c)| {
                        match c {
                            '(' => depth += 1,
                            ')' => depth -= 1,
                            _ => {}
                        }
                        depth == 0
                    })
                    .map_or(rest.len(), |(index, _)| index);
                if rest[..end]
                    .split(',')
                    .any(|item| SPAWN_BAN_LINTS.contains(&item))
                {
                    count += 1;
                }
            }
        }
        count
    }

    /// A `[lints]` / `[workspace.lints]` table lowering one of the lints.
    fn manifest_lowers_lints(text: &str) -> bool {
        // Parsed like Cargo does; a file that does not parse is refused.
        let Ok(manifest) = toml::from_str::<toml::Table>(text) else {
            return true;
        };
        let mut tables = Vec::new();
        if let Some(lints) = manifest.get("lints") {
            tables.push(lints);
        }
        if let Some(lints) = manifest.get("workspace").and_then(|w| w.get("lints")) {
            tables.push(lints);
        }
        tables.into_iter().any(|lints| {
            lints.as_table().is_some_and(|tools| {
                tools.iter().any(|(tool, entries)| {
                    entries.as_table().is_some_and(|entries| {
                        entries.iter().any(|(lint, level)| {
                            let lint = lint.replace('-', "_");
                            let name = if tool == "rust" {
                                lint
                            } else {
                                format!("{tool}::{lint}")
                            };
                            let level = level
                                .as_str()
                                .or_else(|| level.get("level").and_then(toml::Value::as_str))
                                .unwrap_or_default()
                                .replace('-', "_");
                            SPAWN_BAN_LINTS.contains(&name.as_str())
                                && matches!(level.as_str(), "allow" | "warn" | "force_warn")
                        })
                    })
                })
            })
        })
    }

    /// Rustflags allowing one of the lints, or capping every lint.
    fn rustflags_lower_lints(text: &str) -> bool {
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        if compact.contains("--cap-lints") {
            return true;
        }
        // rustc reads `-` in a lint name as `_` (flags themselves keep theirs).
        let compact = compact
            .replace("--force-warn", "\u{4}")
            .replace("--allow", "\u{1}")
            .replace("--warn", "\u{5}")
            .replace("-A", "\u{2}")
            .replace("-W", "\u{3}")
            .replace('-', "_")
            .replace('\u{4}', "--force-warn")
            .replace('\u{1}', "--allow")
            .replace('\u{5}', "--warn")
            .replace('\u{2}', "-A")
            .replace('\u{3}', "-W");
        if compact.contains("__cap_lints") {
            return true;
        }
        SPAWN_BAN_LINTS.iter().any(|lint| {
            [
                format!("-A{lint}"),
                format!("\"-A\",\"{lint}\""),
                format!("--allow={lint}"),
                format!("--allow{lint}"),
                format!("\"--allow\",\"{lint}\""),
                format!("-W{lint}"),
                format!("--warn={lint}"),
                format!("--warn{lint}"),
                format!("\"--warn\",\"{lint}\""),
                format!("--force-warn={lint}"),
                format!("--force-warn{lint}"),
                format!("\"--force-warn\",\"{lint}\""),
            ]
            .iter()
            .any(|form| compact.contains(form.as_str()))
        })
    }

    /// A Cargo configuration that lowers the ban: rustflags, an alias that
    /// shadows `cargo clippy`, an `[env]` value clippy-driver reads, or a rustc
    /// wrapper that can run rustc instead of clippy-driver.
    fn config_lowers_lints(text: &str) -> bool {
        if rustflags_lower_lints(text) {
            return true;
        }
        // Parsed like Cargo does; a file that does not parse is refused.
        let Ok(config) = toml::from_str::<toml::Table>(text) else {
            return true;
        };
        let flags_lower = |flags: &toml::Value| match flags {
            toml::Value::String(flags) => rustflags_lower_lints(flags),
            toml::Value::Array(items) => {
                let joined: Vec<String> = items
                    .iter()
                    .filter_map(toml::Value::as_str)
                    .map(|item| format!("\"{item}\""))
                    .collect();
                rustflags_lower_lints(&format!("[{}]", joined.join(",")))
                    || rustflags_lower_lints(&joined.join(" ").replace('"', ""))
            }
            _ => false,
        };
        if config
            .get("alias")
            .and_then(toml::Value::as_table)
            .is_some_and(|aliases| aliases.contains_key("clippy"))
        {
            return true;
        }
        if config
            .get("env")
            .and_then(toml::Value::as_table)
            .is_some_and(|env| {
                env.keys()
                    .any(|key| key.to_ascii_uppercase().starts_with("CLIPPY_"))
            })
        {
            return true;
        }
        if let Some(build) = config.get("build").and_then(toml::Value::as_table) {
            if build.contains_key("rustc-wrapper") || build.contains_key("rustc-workspace-wrapper")
            {
                return true;
            }
            if build.get("rustflags").is_some_and(flags_lower) {
                return true;
            }
        }
        config
            .get("target")
            .and_then(toml::Value::as_table)
            .is_some_and(|targets| {
                targets
                    .values()
                    .any(|target| target.get("rustflags").is_some_and(flags_lower))
            })
    }

    /// Every way to lower the spawn ban is caught (B6-05).
    #[test]
    fn each_form_of_spawn_ban_bypass_is_caught() {
        // Built at run time so this file's own text holds no bypass.
        let (allow, expect) = (concat!("allow", "("), concat!("expect", "("));
        for source in [
            format!("#[{allow}warnings)] fn f() {{}}"),
            format!("#![{allow}unused, warnings)]"),
            format!("#[{allow}renamed_and_removed_lints, clippy::disallowed_method)] fn f() {{}}"),
            format!("#[cfg_attr(test, {expect}clippy::style))] fn f() {{}}"),
            format!("#[{allow} clippy :: all )] fn f() {{}}"),
        ] {
            assert_eq!(source_bypasses(&source), 1, "{source}");
        }
        assert_eq!(
            source_bypasses(&format!("#[{allow}dead_code)] fn f() {{}}")),
            0
        );
        for manifest in [
            "[lints.clippy]\nstyle = \"allow\"\n",
            "[lints.clippy]\ndisallowed_methods = { level = \"allow\", priority = 1 }\n",
            "[lints.rust]\nwarnings = \"allow\"\n",
            "[workspace.lints.clippy]\nall = \"warn\"\n",
            "[lints]\nclippy.disallowed_methods = \"allow\"\n",
            "[lints.clippy]\ndisallowed-methods = \"allow\"\n",
        ] {
            assert!(manifest_lowers_lints(manifest), "{manifest}");
        }
        assert!(!manifest_lowers_lints(
            "[lints.clippy]\npedantic = \"warn\"\n[dependencies]\nstyle = \"1\"\n"
        ));
        for config in [
            "[build]\nrustflags = [\"-A\", \"clippy::disallowed_methods\"]\n",
            "[build]\nrustflags = [\"-Awarnings\"]\n",
            "[target.x86_64-unknown-linux-gnu]\nrustflags = [\"--cap-lints\", \"allow\"]\n",
            "[build]\nrustflags = [\"--allow=clippy::all\"]\n",
            "[build]\nrustflags = [\"-Aclippy::disallowed-methods\"]\n",
            "[build]\nrustflags = \"--allow clippy::all\"\n",
            "[build]\nrustflags = [\"--allow=clippy::disallowed-methods\"]\n",
            "[build]\nrustflags = [\"--force-warn\", \"clippy::disallowed-methods\"]\n",
            "[build]\nrustflags = \"--force-warn=clippy::all\"\n",
            "[build]\nrustflags = [\"--warn\", \"clippy::style\"]\n",
            "[alias]\nclippy = \"check\"\n",
            "[alias]\nclippy = [\"check\", \"--all-targets\"]\n",
            "[env]\nCLIPPY_CONF_DIR = \"x\"\n",
            "[env]\nCLIPPY_ARGS = { value = \"\", force = true }\n",
        ] {
            assert!(config_lowers_lints(config), "{config}");
        }
        for config in [
            "alias.clippy = \"check\"\n",
            "alias = { clippy = \"check\" }\n",
            "[alias]\n'clippy' = \"check\"\n",
            "env.CLIPPY_CONF_DIR = \"x\"\n",
            "env = { CLIPPY_ARGS = \"\" }\n",
            "[env]\nclippy_conf_dir = \"x\"\n",
            "[build]\nrustc-wrapper = \"w\"\n",
            "build.rustc-workspace-wrapper = \"w\"\n",
            "[target.'cfg(unix)']\nrustflags = [\"-A\", \"clippy::all\"]\n",
            "[build\n",
        ] {
            assert!(config_lowers_lints(config), "{config}");
        }
        assert!(!config_lowers_lints(
            "[alias]\nc = \"check\"\n[env]\nRUST_LOG = \"info\"\n"
        ));
        assert!(!rustflags_lower_lints("[build]\ntarget-dir = \"target\"\n"));
    }

    /// Both clippy files ban the same entry points, every way Tauri can
    /// relaunch the app included (B5-05).
    #[test]
    fn both_clippy_files_ban_the_same_spawn_entry_points() {
        let backend = std::path::Path::new(crate::BACKEND_DIR);
        let paths = |file: std::path::PathBuf| -> std::collections::BTreeSet<String> {
            std::fs::read_to_string(&file)
                .unwrap()
                .split("path = \"")
                .skip(1)
                .map(|rest| rest.split('"').next().unwrap().to_string())
                .collect()
        };
        // Clippy reads `.clippy.toml` before `clippy.toml` in each directory:
        // one there would replace the banned list unseen.
        for dir in [
            backend.to_path_buf(),
            backend.join(".."),
            backend.join("../desktop"),
            backend.join("../desktop/src-tauri"),
        ] {
            assert!(
                !dir.join(".clippy.toml").exists(),
                "{} would override clippy.toml",
                dir.join(".clippy.toml").display()
            );
        }
        let backend_paths = paths(backend.join("clippy.toml"));
        let desktop_paths = paths(backend.join("../desktop/src-tauri/clippy.toml"));
        assert_eq!(backend_paths, desktop_paths);
        let required = [
            "std::process::Command::new",
            "tokio::process::Command::new",
            "open::that",
            "open::that_detached",
            "open::that_in_background",
            "open::with",
            "open::with_detached",
            "open::with_in_background",
            "open::commands",
            "open::with_command",
            "tauri_plugin_shell::Shell::command",
            "tauri_plugin_shell::Shell::sidecar",
            "tauri_plugin_shell::Shell::open",
            "tauri::AppHandle::restart",
            "tauri::AppHandle::request_restart",
            "tauri::process::restart",
            "libc::fork",
            "libc::vfork",
            "libc::forkpty",
            "libc::rfork",
            "libc::clone",
            "libc::syscall",
            "libc::system",
            "libc::popen",
            "libc::execv",
            "libc::execve",
            "libc::execvp",
            "libc::execvpe",
            "libc::execveat",
            "libc::execvP",
            "libc::execl",
            "libc::execle",
            "libc::execlp",
            "libc::fexecve",
            "libc::posix_spawn",
            "libc::posix_spawnp",
            "libc::execlpe",
            "libc::wexecl",
            "libc::wexecle",
            "libc::wexeclp",
            "libc::wexeclpe",
            "libc::wexecv",
            "libc::wexecve",
            "libc::wexecvp",
            "libc::wexecvpe",
            "libc::exect",
            "libc::pdfork",
            "libc::daemon",
            "tauri_plugin_shell::open::open",
            "std::env::var",
            "std::env::var_os",
            "std::env::vars",
            "std::env::vars_os",
            "std::env::set_var",
            "std::env::remove_var",
            "libc::getenv",
            "libc::secure_getenv",
            "libc::_NSGetEnviron",
            "libc::setenv",
            "libc::unsetenv",
            "libc::putenv",
            "libc::clearenv",
        ];
        for entry in required {
            assert!(desktop_paths.contains(entry), "{entry} is not banned");
        }
    }

    /// A parent holding credentials under names no deny-list knows.
    const UNLISTED_CREDENTIALS: &[(&str, &str)] = &[
        ("PATH", "/usr/bin"),
        ("HOME", "/home/u"),
        ("MYSQL_PWD", "sentinel-mysql"),
        ("DATABASE_URL", "postgres://u:p@h/d"),
        ("DEPLOY_PASSPHRASE", "sentinel-passphrase"),
        ("SENTRY_DSN", "https://key@sentry.example/1"),
        ("ANTHROPIC_API_KEY", "sentinel-anthropic"),
        ("CLAUDE_CODE_OAUTH_TOKEN", "sentinel-oauth"),
        ("OPENAI_API_KEY", "sentinel-openai"),
        ("AWS_SECRET_ACCESS_KEY", "sentinel-aws"),
        ("KRONN_ENCRYPTION_KEK", "sentinel-kek"),
        ("CLAUDE_CONFIG_DIR", "/home/u/.claude"),
        ("CODEX_HOME", "/home/u/.codex"),
        ("XDG_CONFIG_HOME", "/home/u/.config"),
        ("KRONN_DOCS_LOG_LEVEL", "debug"),
        ("PYTHONPATH", "/opt/docs"),
    ];

    fn set_names(command: &std::process::Command) -> Vec<String> {
        command
            .get_envs()
            .filter(|(_, value)| value.is_some())
            .map(|(name, _)| name.to_string_lossy().into_owned())
            .collect()
    }

    /// Discovery probes read their CLI's own login (config directories,
    /// XDG) and nothing that is a credential, under any name (B5-08).
    #[test]
    fn discovery_probes_keep_their_login_and_no_credential() {
        use crate::core::child_env::{with_parent_env, AgentFamily};
        let (claude, codex, other) = with_parent_env(UNLISTED_CREDENTIALS, || {
            (
                // Only the built command is inspected, never run: programs
                // that exist nowhere, so no real CLI of the machine is
                // involved (KT-1189).
                discovery_cmd("kronn-absent-claude", AgentFamily::Claude),
                discovery_cmd("kronn-absent-codex", AgentFamily::Codex),
                discovery_cmd("kronn-absent-npx", AgentFamily::Other),
            )
        });
        let allowed = |family: &str| -> Vec<&str> {
            match family {
                "claude" => vec!["PATH", "HOME", "XDG_CONFIG_HOME", "CLAUDE_CONFIG_DIR"],
                "codex" => vec!["PATH", "HOME", "XDG_CONFIG_HOME", "CODEX_HOME"],
                _ => vec!["PATH", "HOME", "XDG_CONFIG_HOME"],
            }
        };
        for (family, command) in [
            ("claude", claude.as_std()),
            ("codex", codex.as_std()),
            ("other", other.as_std()),
        ] {
            let mut got = set_names(command);
            got.sort();
            let mut want = allowed(family);
            want.sort();
            assert_eq!(got, want, "{family}");
            assert_eq!(
                command.get_current_dir(),
                Some(std::env::temp_dir().as_path())
            );
        }
    }

    /// The relaunched desktop is Kronn itself: its own environment, never
    /// the forbidden names.
    #[test]
    fn the_self_restart_keeps_kronn_but_no_forbidden_name() {
        let restart = full_env_sync_cmd("kronn", FullEnvReason::SelfRestart);
        for name in crate::core::child_env::FORBIDDEN {
            assert!(restart
                .get_envs()
                .any(|(key, value)| key == *name && value.is_none()));
        }
    }

    #[test]
    fn sync_cmd_creates_command() {
        let cmd = sync_tool_cmd("echo");
        drop(cmd);
    }

    #[tokio::test]
    async fn async_cmd_runs_successfully() {
        let output = tool_cmd("echo")
            .arg("hello")
            .output()
            .await
            .expect("echo should succeed");
        assert!(output.status.success());
    }

    #[test]
    fn sync_cmd_runs_successfully() {
        let output = sync_tool_cmd("echo")
            .arg("hello")
            .output()
            .expect("echo should succeed");
        assert!(output.status.success());
    }

    /// Verify that on Windows we skip resolution for paths that are already
    /// explicit (so we don't double-resolve `C:\Program Files\nodejs\npx.cmd`
    /// or break callers that pass a `PathBuf`). This is a unit test for the
    /// guard logic only — it runs on Windows (the function is `cfg`-gated
    /// out elsewhere) and exercises the early-return cases.
    #[cfg(target_os = "windows")]
    #[test]
    fn resolve_windows_program_skips_explicit_paths() {
        use std::ffi::OsString;
        // Absolute path → skip
        let abs = OsString::from(r"C:\Program Files\nodejs\npx.cmd");
        assert!(
            resolve_windows_program(&abs).is_none(),
            "absolute path with backslash + extension must skip resolution"
        );
        // Relative path containing slash → skip
        let rel = OsString::from("./bin/foo");
        assert!(
            resolve_windows_program(&rel).is_none(),
            "path containing slash must skip resolution"
        );
        // Bare extension → skip (Windows can resolve .exe natively)
        let with_ext = OsString::from("npx.cmd");
        // We skip on extension presence — caller passes the explicit form.
        assert!(
            resolve_windows_program(&with_ext).is_none(),
            "name with extension must skip resolution"
        );
    }
}

/// KT-1633. Not behind `full-tests`: the macOS portability leg builds without
/// it and must still prove the argv of a background spawn.
#[cfg(all(test, unix))] // asserts the taskpolicy/nice launchers, POSIX only
mod background_argv_tests {
    use super::*;
    use background_priority::{plan, HostOs};

    /// A background spawn starts the host's priority launcher with the program
    /// as its argument; a normal one, or one the owner switched off, starts the
    /// program itself. Async and sync spawns agree.
    #[test]
    fn a_background_spawn_runs_the_program_behind_the_priority_launcher() {
        for (os, launcher, flags) in [
            (HostOs::MacOs, "/usr/sbin/taskpolicy", vec!["-b"]),
            (HostOs::Linux, "/usr/bin/nice", vec!["-n", "10"]),
        ] {
            let background = plan(Priority::Background, true, os, |_| true);
            let asynchronous = async_cmd_planned(OsStr::new("cargo"), ChildRoute::Tool, background);
            let synchronous = sync_cmd_planned(OsStr::new("cargo"), ChildRoute::Tool, background);
            let mut expected: Vec<&str> = flags;
            expected.push("cargo");
            for std_cmd in [asynchronous.as_std(), &synchronous] {
                assert_eq!(std_cmd.get_program(), launcher, "{os:?}");
                let args: Vec<_> = std_cmd.get_args().collect();
                assert_eq!(args, expected, "{os:?}");
            }

            let normal = plan(Priority::Normal, true, os, |_| true);
            let cmd = sync_cmd_planned(OsStr::new("cargo"), ChildRoute::Tool, normal);
            assert_eq!(cmd.get_program(), "cargo");
            assert_eq!(cmd.get_args().count(), 0);

            let switched_off = plan(Priority::Background, false, os, |_| true);
            let cmd = async_cmd_planned(OsStr::new("cargo"), ChildRoute::Tool, switched_off);
            assert_eq!(cmd.as_std().get_program(), "cargo");
            assert_eq!(cmd.as_std().get_args().count(), 0);
        }
    }
}
