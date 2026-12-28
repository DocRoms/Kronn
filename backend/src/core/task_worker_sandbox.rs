//! KT-1255 — run Kronn's own builds of a worker lane under the worker's sandbox.
//!
//! The lane's first build (`cargo test --lib --no-run`, KT-1250/KT-1736) and the toolchain
//! smoke check (KT-1246) are started by Kronn, not by the worker, so they do
//! not inherit the worker's Claude sandbox. They used to run as the host user:
//! harmless while a lane is provisioned at `HEAD == base`, but any later
//! relaunch that rebuilds after the worker changed `Cargo.lock` or a build
//! script would have run worker-written code (`build.rs`, a proc-macro) with
//! the host's rights.
//!
//! [`SandboxedProbeRunner`] closes that: it wraps each probe in the host's OS
//! sandbox, with the same filesystem policy as
//! `agents::runner::claude_task_worker_settings` — write only the lane's
//! [`WorkerLane::write_roots`] and the lane's own temp dir (no global
//! `/tmp`), read as before — and is stricter on the channels that settings
//! file cannot express: no outbound connection at all, no Mach lookup beyond
//! a short list, fresh PID/IPC namespaces on Linux. It fails closed: a host
//! with no usable sandbox mechanism refuses the command and says why, it
//! never falls back to running it unconfined.
//!
//! KT-1268: the principal's persisted validations (`cargo test`, `vitest`, the
//! `cargo metadata` that sizes their target) are Quick Exec commands run in
//! the worker's tree at integration — the same worker-written `build.rs`,
//! proc-macros and tests. [`Confinement`] is this profile and this launcher
//! (own session, no terminal) for a Quick Exec command: there is no second
//! profile.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use tokio_util::sync::CancellationToken;

use crate::core::child_env::ChildRoute;
use crate::core::process_probe::{ProbeCommand, ProbeOutcome, ProbeRunner, ProcessProbeRunner};

/// macOS' Seatbelt front-end.
const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";
/// Linux' unprivileged namespace sandbox.
const BWRAP: &str = "bwrap";
const TMPDIR_ENV: &str = "TMPDIR";

/// Mach services a confined build may look up, and why. Anything else — in
/// particular `launchd` (`launchctl submit`), Launch Services (`open`), XPC
/// and `cfprefsd` — is refused: a lookup is how a process asks the host to
/// start something outside the sandbox. A toolchain that needs one more fails
/// closed (the build is recorded failed, the worker launches cold).
pub const SEATBELT_MACH_SERVICES: &[&str] = &[
    // Logging of every libSystem process.
    "com.apple.logd",
    // libnotify, initialised by libSystem.
    "com.apple.system.notification_center",
    // getpwuid / getgrgid, used for the home directory and the user name.
    "com.apple.system.opendirectoryd.libinfo",
    // confstr(_CS_DARWIN_USER_TEMP_DIR): the per-user temp path of a tool
    // that ignores `TMPDIR`.
    "com.apple.bsd.dirhelper",
];

/// The OS facility that confines a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mechanism {
    Seatbelt,
    Bubblewrap,
}

impl Mechanism {
    /// The mechanism of this host, when it has one Kronn drives.
    pub fn of_host() -> Option<Self> {
        if cfg!(target_os = "macos") {
            Some(Self::Seatbelt)
        } else if cfg!(target_os = "linux") {
            Some(Self::Bubblewrap)
        } else {
            None
        }
    }

    /// The program that applies this mechanism.
    pub fn launcher(self) -> &'static str {
        match self {
            Self::Seatbelt => SANDBOX_EXEC,
            Self::Bubblewrap => BWRAP,
        }
    }

    /// The mechanism of this host once it proved it can apply it, otherwise
    /// why not (KT-1268): the one detection every confined launch goes
    /// through — a validation of a worker's tree and the lane's first build and
    /// toolchain smoke check alike — so none of them fails on a spawn error of
    /// a launcher that is missing or cannot apply its sandbox. Only a success
    /// is remembered: a host that gains `bwrap` is picked up without a restart.
    pub fn usable_on_host() -> Result<Self, String> {
        if let Some(refusal) = crate::core::cmd::real_sandbox_refusal() {
            return Err(refusal);
        }
        Self::usable_from(Self::of_host(), Self::check_usable_remembered)
    }

    /// [`Mechanism::usable_on_host`] with the host's mechanism and the check of
    /// its launcher injected.
    fn usable_from(
        mechanism: Option<Self>,
        check: impl FnOnce(Self) -> Result<(), String>,
    ) -> Result<Self, String> {
        let mechanism =
            mechanism.ok_or_else(|| no_mechanism_reason("a command of a worker's tree"))?;
        check(mechanism)?;
        Ok(mechanism)
    }

    /// [`Mechanism::check_usable`], answered from memory once it succeeded: the
    /// launcher is one `true` process per mechanism, not one per command.
    fn check_usable_remembered(self) -> Result<(), String> {
        static SEATBELT: OnceLock<()> = OnceLock::new();
        static BUBBLEWRAP: OnceLock<()> = OnceLock::new();
        let proven = match self {
            Self::Seatbelt => &SEATBELT,
            Self::Bubblewrap => &BUBBLEWRAP,
        };
        if proven.get().is_some() {
            return Ok(());
        }
        self.check_usable()?;
        let _ = proven.set(());
        self.diagnose_ancestor_rules();
        Ok(())
    }

    /// `Ok` when this host can apply the mechanism to a command, otherwise why
    /// not (KT-1268). [`Mechanism::of_host`] only names the mechanism the OS
    /// family has: a Linux host without `bwrap`, or a container that forbids
    /// user namespaces, has none that works, and a validation must then be
    /// refused for that reason, not fail on a spawn error.
    pub fn check_usable(self) -> Result<(), String> {
        self.check_launcher(self.launcher())
    }

    /// [`Mechanism::check_usable`] with the launcher program injected: runs
    /// `true` under the real profile with nothing writable.
    fn check_launcher(self, program: &str) -> Result<(), String> {
        // Nothing writable, nothing hidden: no path to spell, so never an error.
        let (mut args, true_program) = match self {
            Self::Seatbelt => (
                vec!["-p".to_string(), seatbelt_profile(&[])?],
                "/usr/bin/true",
            ),
            Self::Bubblewrap => (bubblewrap_args(&[])?, "true"),
        };
        args.push(true_program.to_string());
        run_launcher(program, &args)
    }

    /// KT-2311 — the profile [`Mechanism::check_usable`] runs hides no folder,
    /// so it never compiles the block above a hidden one. Once per process,
    /// that block is run on its own and a refusal logged, naming the operation
    /// this macOS does not know. Nothing else changes: every launch that hides
    /// a folder then still fails closed.
    fn diagnose_ancestor_rules(self) {
        static ONCE: std::sync::Once = std::sync::Once::new();
        if self != Self::Seatbelt {
            return;
        }
        ONCE.call_once(|| {
            let refusal = ancestor_rules_refusal(|profile| {
                let args = [
                    "-p".to_string(),
                    profile.to_string(),
                    "/usr/bin/true".to_string(),
                ];
                run_launcher(self.launcher(), &args)
            });
            if let Some(refusal) = refusal {
                tracing::error!("{refusal}");
            }
        });
    }
}

/// The path [`ancestor_probe_profile`] closes: nothing is there.
const ANCESTOR_PROBE_PATH: &str = "/nonexistent/kronn-ancestor-probe/hidden";

/// A profile that only denies `operations` above [`ANCESTOR_PROBE_PATH`]; all
/// of them is exactly the block a launch that hides a folder carries.
fn ancestor_probe_profile(operations: &[&str]) -> Result<String, String> {
    let block =
        crate::core::trust_sandbox::seatbelt_ancestor_rules(&[PathBuf::from(ANCESTOR_PROBE_PATH)])?;
    let all = crate::core::trust_sandbox::ANCESTOR_OPERATIONS.join(" ");
    let block = block.replacen(&all, &operations.join(" "), 1);
    Ok(format!("(version 1)\n(allow default)\n{block}"))
}

/// What to log when `check` refuses the block above a hidden folder: the
/// operations it also refuses alone, else the block as a whole. `None` when
/// the block is accepted.
fn ancestor_rules_refusal(check: impl Fn(&str) -> Result<(), String>) -> Option<String> {
    let operations = crate::core::trust_sandbox::ANCESTOR_OPERATIONS;
    let check = |operations: &[&str]| ancestor_probe_profile(operations).and_then(|p| check(&p));
    let refused = check(operations).err()?;
    let unknown: Vec<&str> = operations
        .iter()
        .copied()
        .filter(|operation| check(&[operation]).is_err())
        .collect();
    let named = if unknown.is_empty() {
        format!("the rule `(deny {} …)`", operations.join(" "))
    } else {
        format!("the Seatbelt operation(s) {}", unknown.join(", "))
    };
    Some(format!(
        "this macOS refuses {named}, which keeps a folder above a hidden one from being \
         renamed or cloned ({refused}): every launch that hides a folder fails closed \
         until Kronn stops naming it"
    ))
}

/// Runs the sandbox `program` with `args`: `Ok` when it exits 0, otherwise why
/// not.
fn run_launcher(program: &str, args: &[String]) -> Result<(), String> {
    let route = ChildRoute::QuickExec;
    let mut command = crate::core::cmd::sync_cmd(program, route);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    crate::core::child_env::seal(&mut command, route, &[]);
    let unusable = |why: String| {
        format!(
            "the sandbox launcher `{program}` is unusable on this host ({why}); \
                 worker-written code is never run unconfined"
        )
    };
    match command.output() {
        Ok(output) if output.status.success() => Ok(()),
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr.lines().next().unwrap_or("").trim();
            let status = output.status;
            Err(unusable(if detail.is_empty() {
                format!("it exited with {status}")
            } else {
                format!("it exited with {status}: {detail}")
            }))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(unusable("it is not installed".to_string()))
        }
        Err(error) => Err(unusable(format!("it cannot be started: {error}"))),
    }
}

/// A way to start a command under an OS sandbox: the worker's lane
/// ([`Confinement`]) or the profile of what a trust level grants
/// ([`crate::core::trust_sandbox::LevelConfinement`]).
pub trait CommandConfinement: Send + Sync {
    /// The process `probe` becomes under this confinement, not yet started, at
    /// `probe.priority` (KT-1633): the priority launcher goes in front of the
    /// sandbox's own. `Err` when the sandbox cannot spell a path it must carry
    /// (KT-2273): the command is then not run.
    fn command(
        &self,
        probe: &ProbeCommand,
        route: ChildRoute,
    ) -> Result<tokio::process::Command, String>;
}

impl CommandConfinement for Confinement {
    fn command(
        &self,
        probe: &ProbeCommand,
        route: ChildRoute,
    ) -> Result<tokio::process::Command, String> {
        Confinement::command(self, probe, route)
    }
}

/// A worker's lane as the sandbox needs it: where it writes, how it is
/// provisioned and the environment that comes with it. The lane itself lives
/// above this crate (`core::task_worker_env::WorkerLane`, the only
/// implementation, `only_the_worker_lane_describes_a_lane` checks it). The
/// sandbox opens to writes what `write_roots` and `tmp_dir` answer: a second
/// implementation is a security decision. What else is opened or hidden, and in
/// which order a launch is refused, is decided here.
pub trait SandboxLane: Sized {
    /// What a provisioned lane was given.
    type Provisioned;

    /// The lane of a canonical worktree path. Creates nothing.
    fn for_worktree(worktree: &Path) -> Result<Self, String>;
    /// The lane of `work_dir`, provisioned for a launch.
    fn prepare(work_dir: &Path) -> Result<(Self, Self::Provisioned), String>;
    fn name(&self) -> &str;
    fn worktree(&self) -> &Path;
    /// The canonical checkout that owns a managed worktree.
    fn main_checkout(&self) -> Option<&Path>;
    fn write_roots(&self) -> Vec<PathBuf>;
    fn tmp_dir(&self) -> PathBuf;
    fn warnings(provisioned: &Self::Provisioned) -> &[String];
    /// Environment for an already provisioned lane whose sources stay read-only.
    fn verification_env(&self) -> Vec<(&'static str, OsString)>;
    fn env(&self, provisioned: &Self::Provisioned) -> Vec<(&'static str, OsString)>;
    /// The environment of a command that runs in the lane without its sandbox.
    fn unconfined_env(&self, provisioned: &Self::Provisioned) -> Vec<(&'static str, OsString)>;
}

/// What a confined command may write. Everything else on disk is read-only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SandboxPolicy {
    pub write_roots: Vec<PathBuf>,
    /// The lane's own scratch directory, inside a write root. The confined
    /// command gets it as `TMPDIR`; no global temp directory is writable.
    pub temp_dir: PathBuf,
    /// The Docker socket the command may connect to, and nothing else on the
    /// network. Only a validation of a project whose human opened Docker to its
    /// validations carries one (KT-1433): the socket is the host's root.
    pub docker_socket: Option<PathBuf>,
    /// Directories the command can neither read nor write (KT-1492): the Kronn
    /// data directory, for a validation a trust level reached Docker for.
    pub hidden: Vec<PathBuf>,
    /// Files inside a write root the command may read but never write nor
    /// replace: the worktree's `.git` pointer (KT-1745). Whatever Kronn runs in
    /// that worktree afterwards trusts what the pointer names.
    pub read_only: Vec<PathBuf>,
    /// Trees under which EVERY `.git` entry, at any depth, is read-only (KT-1745):
    /// the nested repositories of a worktree (submodules) carry a configuration
    /// Kronn's own git commands could read.
    pub read_only_git_under: Vec<PathBuf>,
}

impl SandboxPolicy {
    /// The worker's own write roots: its worktree and its lane's Cargo target.
    /// The host's `CARGO_HOME` and dependency caches stay read-only.
    pub fn for_lane(lane: &impl SandboxLane) -> Self {
        Self {
            write_roots: lane.write_roots(),
            temp_dir: lane.tmp_dir(),
            docker_socket: None,
            hidden: Vec::new(),
            read_only: vec![lane.worktree().join(".git")],
            read_only_git_under: vec![lane.worktree().to_path_buf()],
        }
    }

    /// The policy of a task worktree, derived the same way the worker's
    /// sandbox settings derive theirs.
    pub fn for_worktree<L: SandboxLane>(work_dir: &Path) -> Result<Self, String> {
        let worktree = work_dir.canonicalize().map_err(|error| {
            format!(
                "cannot canonicalize task worktree {}: {error}",
                work_dir.display()
            )
        })?;
        Ok(Self::for_lane(&L::for_worktree(&worktree)?))
    }

    /// The directories the command may write: the lane's roots and its own
    /// temp dir, nothing else (no `/tmp`, `/var/tmp` or per-user cache).
    /// Resolved through symlinks, because Seatbelt matches real paths.
    fn writable(&self) -> Vec<PathBuf> {
        // KT-2131 — a root the worker swapped for a link is never granted.
        let mut roots: Vec<PathBuf> = self
            .write_roots
            .iter()
            .chain(std::iter::once(&self.temp_dir))
            .filter_map(|root| self.resolved_in_place(root).map(|(real, _, _)| real))
            .collect();
        roots.sort();
        roots.dedup();
        roots
    }

    /// `path` resolved once, with the parent of the outermost write root holding
    /// it (no write root) and the part below: `None` when any component on the
    /// way, `path` included, is a link. Resolved once, so a root toggled to a
    /// link meanwhile cannot have one answer checked and another granted.
    fn resolved_in_place(&self, path: &Path) -> Option<(PathBuf, PathBuf, PathBuf)> {
        let outer = self
            .write_roots
            .iter()
            .filter(|root| path.starts_with(root))
            .min_by_key(|root| root.components().count())
            .map_or(path, PathBuf::as_path);
        let anchor = outer.parent()?;
        let below = path.strip_prefix(anchor).ok()?;
        let real = real_path(path);
        if real != real_path(anchor).join(below) {
            return None;
        }
        // A dangling link resolves as if it were not there: refused by its kind.
        let linked = path
            .ancestors()
            .take_while(|step| *step != anchor)
            .any(|step| std::fs::symlink_metadata(step).is_ok_and(|meta| meta.is_symlink()));
        (!linked).then(|| (real, anchor.to_path_buf(), below.to_path_buf()))
    }
}

pub use crate::core::fs_guard::real_path;

/// `path` with its parent resolved through symlinks and its own last component
/// kept as is: a file replaced by a symlink is still that file's name.
fn protected_path(path: &Path) -> PathBuf {
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => real_path(parent).join(name),
        _ => path.to_path_buf(),
    }
}

/// KT-2273 — `path` as the text a sandbox argument or profile carries. A path that
/// is not UTF-8 has no exact text, and a lossy one would confine another path.
pub(crate) fn sandbox_text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| crate::agents::read_only_repos::not_utf8_refusal(path))
}

/// A Seatbelt string literal: `\` and `"` escaped.
pub fn seatbelt_literal(path: &Path) -> Result<String, String> {
    let text = sandbox_text(path)?;
    refuse_control(path, text)?;
    Ok(format!(
        "\"{}\"",
        text.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

/// The Seatbelt profile of `writable`: **deny by default**, then only what a
/// toolchain needs.
///
/// - files: read anywhere (as the worker does), write only under `writable`
///   and the few device nodes a process needs;
/// - network: no outbound connection of any kind (loopback and Unix sockets
///   included — the Kronn API, Ollama and a local database are all reachable
///   that way); a loopback socket may be bound and accepted on;
/// - IPC: Mach lookups only for [`SEATBELT_MACH_SERVICES`], no POSIX shared
///   memory or semaphores, no IOKit;
/// - processes: may exec and fork, may signal only its own sandbox;
/// - terminals: no read, write or ioctl on any tty (`/dev/tty`, `ttysNNN`,
///   `ptyXX`, `/dev/console`, `/dev/ptmx`) and no `pseudo-tty`: with the
///   probe in its own session ([`crate::core::process_probe::detach_from_terminal`])
///   there is no controlling terminal to inject keystrokes into, and this
///   closes the path by name for a terminal it could still reach. `/dev/null`
///   and `/dev/fd/N` (its own piped stdio, `/dev/stdout`) are what a build
///   writes to; `file-ioctl` stays open for them and for plain files.
pub fn seatbelt_profile(writable: &[PathBuf]) -> Result<String, String> {
    seatbelt_profile_with(writable, None)
}

/// [`seatbelt_profile`], plus outbound connections to `docker_socket` alone,
/// by its path and by the real path behind it.
pub(crate) fn seatbelt_profile_with(
    writable: &[PathBuf],
    docker_socket: Option<&Path>,
) -> Result<String, String> {
    let mut profile = String::from(
        "(version 1)\n\
         (deny default)\n\
         (allow process-exec)\n\
         (allow process-fork)\n\
         (allow process-info* (target same-sandbox))\n\
         (allow signal (target same-sandbox))\n\
         (allow sysctl-read)\n\
         (allow file-read*)\n\
         (allow file-map-executable)\n\
         (allow file-ioctl)\n",
    );
    profile.push_str("(allow mach-lookup\n");
    for service in SEATBELT_MACH_SERVICES {
        profile.push_str(&format!("  (global-name \"{service}\")\n"));
    }
    profile.push_str(")\n(allow file-write*\n");
    for root in writable {
        profile.push_str(&format!("  (subpath {})\n", seatbelt_literal(root)?));
    }
    profile.push_str(
        "  (literal \"/dev/null\")\n  (literal \"/dev/zero\")\n  \
         (literal \"/dev/dtracehelper\")\n  (regex #\"^/dev/fd/\"))\n",
    );
    profile.push_str(
        "(allow network-bind (local ip \"localhost:*\"))\n\
         (allow network-inbound (local ip \"localhost:*\"))\n",
    );
    if let Some(socket) = docker_socket {
        let mut paths = vec![socket.to_path_buf(), real_path(socket)];
        paths.dedup();
        profile.push_str("(allow network-outbound\n");
        for path in paths {
            profile.push_str(&format!(
                "  (remote unix-socket (path-literal {}))\n",
                seatbelt_literal(&path)?
            ));
        }
        profile.push_str(")\n");
    }
    // Last rule wins, so this must stay the final rule: the terminals are out
    // of reach whatever the allowances above say. A pty the build would start
    // for itself is not reachable either — `pseudo-tty` is not granted, and a
    // cargo compile has no use for one.
    profile.push_str(
        "(deny file-read-data file-write* file-ioctl\n  (vnode-type TTY)\n  \
         (literal \"/dev/tty\")\n  (literal \"/dev/console\")\n  (literal \"/dev/ptmx\")\n  \
         (regex #\"^/dev/tty\")\n  (regex #\"^/dev/pty\"))\n",
    );
    Ok(profile)
}

/// `bwrap` arguments of `writable`: the filesystem read-only with only the
/// roots writable, and fresh network, PID and IPC namespaces (no connection
/// out, no host process visible or signalable, no shared SysV IPC). `/dev` is
/// a private minimal one (its `/dev/shm` is not the host's), and `/run` and
/// `/tmp` are emptied so the host's service sockets (the systemd user bus, the
/// Docker socket, an SSH agent) cannot be reached by path.
pub fn bubblewrap_args(writable: &[PathBuf]) -> Result<Vec<String>, String> {
    bubblewrap_args_with(writable, None)
}

/// [`bubblewrap_args`], plus `docker_socket` bound back at its path: a Unix
/// socket is reached by path, so the empty network namespace does not cut it.
pub(crate) fn bubblewrap_args_with(
    writable: &[PathBuf],
    docker_socket: Option<&Path>,
) -> Result<Vec<String>, String> {
    bubblewrap_args_hiding(writable, docker_socket, &[])
}

/// [`bubblewrap_args_with`], plus an empty tmpfs over each existing `hidden`
/// directory (KT-1492: the Kronn data dir). The mounts are emitted here, after
/// every bind (so the tmpfs stays on top) and before the namespace flags and
/// the `--` sentinel: no caller splices into a finished list, and the command
/// pushed after it can never be taken for an option.
pub(crate) fn bubblewrap_args_hiding(
    writable: &[PathBuf],
    docker_socket: Option<&Path>,
    hidden: &[PathBuf],
) -> Result<Vec<String>, String> {
    bubblewrap_args_masking(
        writable,
        docker_socket,
        hidden,
        &crate::core::trust_sandbox::runtime_channels(),
    )
}

/// [`bubblewrap_args_hiding`] for `policy`. The lane empties `/tmp` and `/run`: a
/// worktree there that the command may not write is bound back read-only, where a
/// write root would be, so every mask still comes after it.
fn bubblewrap_args_showing(
    policy: &SandboxPolicy,
    writable: &[PathBuf],
) -> Result<Vec<String>, String> {
    let emptied = ["/tmp", "/run"].map(Path::new);
    let shown: Vec<PathBuf> = policy
        .read_only_git_under
        .iter()
        .map(|tree| real_path(tree))
        .filter(|tree| {
            emptied
                .iter()
                .any(|dir| tree.starts_with(dir) && tree != dir)
        })
        .filter(|tree| !writable.iter().any(|root| tree.starts_with(root)))
        .collect();
    let roots = [shown.as_slice(), writable].concat();
    let mut args = bubblewrap_args_hiding(&roots, policy.docker_socket.as_deref(), &policy.hidden)?;
    for tree in &shown {
        let tree = sandbox_text(tree)?;
        let bind = args.windows(3).position(|w| w == ["--bind", tree, tree]);
        args[bind.ok_or("a worktree lost its bind")?] = "--ro-bind".to_string();
    }
    Ok(args)
}

/// [`bubblewrap_args_hiding`] with the host's container and VM runtimes masked
/// (KT-2311): a socket or key under the home is reached by path, and the empty
/// network namespace does not cut it. The given `docker_socket` is bound back
/// after the masks.
pub(crate) fn bubblewrap_args_masking(
    writable: &[PathBuf],
    docker_socket: Option<&Path>,
    hidden: &[PathBuf],
    runtimes: &crate::core::trust_sandbox::RuntimeChannels,
) -> Result<Vec<String>, String> {
    let mut args: Vec<String> = [
        "--ro-bind",
        "/",
        "/",
        "--dev",
        "/dev",
        "--proc",
        "/proc",
        "--tmpfs",
        "/run",
        "--tmpfs",
        "/tmp",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    // After the tmpfs mounts: a root under `/tmp` is bound back on top.
    for root in writable {
        let root = sandbox_text(root)?.to_string();
        args.extend(["--bind".to_string(), root.clone(), root]);
    }
    args.extend(crate::core::trust_sandbox::bubblewrap_runtime_args(
        &lane_runtime_channels(runtimes, docker_socket, writable),
    )?);
    if let Some(socket) = docker_socket {
        let real = sandbox_text(&real_path(socket))?.to_string();
        let at = sandbox_text(socket)?.to_string();
        args.extend(["--bind".to_string(), real, at]);
    }
    args.extend(crate::core::trust_sandbox::bubblewrap_hide_args(hidden)?);
    args.extend(
        [
            "--unshare-net",
            "--unshare-pid",
            "--unshare-ipc",
            "--die-with-parent",
            "--new-session",
            "--",
        ]
        .into_iter()
        .map(String::from),
    );
    Ok(args)
}

/// The runtime channels a lane masks (KT-2311): all but the socket it was given,
/// and none under `/run` or `/tmp`, which the lane already empties, unless a
/// `writable` root binds it back.
pub(crate) fn lane_runtime_channels(
    runtimes: &crate::core::trust_sandbox::RuntimeChannels,
    docker_socket: Option<&Path>,
    writable: &[PathBuf],
) -> crate::core::trust_sandbox::RuntimeChannels {
    let given: Vec<PathBuf> = docker_socket
        .map(|socket| vec![socket.to_path_buf(), real_path(socket)])
        .unwrap_or_default();
    let bound: Vec<PathBuf> = writable
        .iter()
        .flat_map(|root| [root.clone(), real_path(root)])
        .collect();
    let emptied = |path: &Path| {
        let forms = [path.to_path_buf(), real_path(path)];
        let bound_back = forms
            .iter()
            .any(|path| bound.iter().any(|root| path.starts_with(root)));
        forms
            .iter()
            .any(|path| (path.starts_with("/run") || path.starts_with("/tmp")) && !bound_back)
    };
    crate::core::trust_sandbox::RuntimeChannels {
        files: runtimes
            .files
            .iter()
            .filter(|file| !emptied(file))
            .filter(|file| !given.contains(file) && !given.contains(&real_path(file)))
            .cloned()
            .collect(),
        dirs: runtimes
            .dirs
            .iter()
            .filter(|dir| !emptied(dir))
            .cloned()
            .collect(),
        // The lane's root is read-only already.
        read_only: Vec::new(),
    }
}

/// Wrap `probe` so the OS sandbox runs it, with the lane's temp dir as its
/// `TMPDIR`. Pure: no process is started.
pub fn confine(
    mechanism: Mechanism,
    policy: &SandboxPolicy,
    probe: &ProbeCommand,
) -> Result<ProbeCommand, String> {
    let writable = policy.writable();
    let (program, mut args) = match mechanism {
        Mechanism::Seatbelt => (
            mechanism.launcher().to_string(),
            vec![
                "-p".to_string(),
                seatbelt_profile_read_only(
                    seatbelt_profile_hiding(
                        &writable,
                        policy.docker_socket.as_deref(),
                        &policy.hidden,
                    )?,
                    &policy.read_only,
                    &policy.read_only_git_under,
                )?,
            ],
        ),
        Mechanism::Bubblewrap => (
            mechanism.launcher().to_string(),
            bubblewrap_args_read_only(
                bubblewrap_args_showing(policy, &writable)?,
                &policy.read_only,
                &policy.read_only_git_under,
            )?,
        ),
    };
    args.push(probe.program.clone());
    args.extend(probe.args.iter().cloned());
    let mut env: Vec<(String, OsString)> = probe
        .env
        .iter()
        .filter(|(name, _)| name != TMPDIR_ENV)
        .cloned()
        .collect();
    env.push((
        TMPDIR_ENV.to_string(),
        real_path(&policy.temp_dir).into_os_string(),
    ));
    if let Some(socket) = &policy.docker_socket {
        env.retain(|(name, _)| name != "DOCKER_HOST");
        env.push((
            "DOCKER_HOST".to_string(),
            format!("unix://{}", sandbox_text(socket)?).into(),
        ));
    }
    Ok(ProbeCommand {
        program,
        args,
        cwd: probe.cwd.clone(),
        env,
        timeout: probe.timeout,
        priority: probe.priority,
        clean_env: probe.clean_env,
    })
}

/// [`seatbelt_profile_with`], plus a deny over each `hidden` directory
/// (KT-1492: the Kronn data dir). Appended last: the last matching rule wins.
fn seatbelt_profile_hiding(
    writable: &[PathBuf],
    docker_socket: Option<&Path>,
    hidden: &[PathBuf],
) -> Result<String, String> {
    let mut profile = seatbelt_profile_with(writable, docker_socket)?;
    profile.push_str(&crate::core::trust_sandbox::seatbelt_hide_rules(hidden)?);
    Ok(profile)
}

/// `profile` plus a write deny over each `read_only` file, last so it wins.
pub fn seatbelt_profile_read_only(
    mut profile: String,
    read_only: &[PathBuf],
    git_under: &[PathBuf],
) -> Result<String, String> {
    if !read_only.is_empty() {
        profile.push_str("(deny file-write*\n");
        for path in read_only {
            profile.push_str(&format!(
                "  (literal {})\n",
                seatbelt_literal(&protected_path(path))?
            ));
        }
        profile.push_str(")\n");
    }
    // The `.git` of the worktree and of each repository that EXISTS in it when the
    // sandbox starts (a submodule: its configuration is what Kronn's git commands
    // would read). A repository the worker creates later (`git init vendor/pkg`,
    // terraform git modules, Composer source installs, Bundler git gems) is not
    // denied: Kronn's own checks refuse to stage or run git in a new one.
    // `.git`, whatever its case (a case-insensitive volume).
    let mut parents: Vec<PathBuf> = Vec::new();
    for root in git_under {
        let root = real_path(root);
        parents.push(root.clone());
        parents.extend(
            nested_git_entries(&root)
                .into_iter()
                .filter_map(|entry| entry.parent().map(Path::to_path_buf)),
        );
    }
    parents.sort();
    parents.dedup();
    for parent in parents {
        profile.push_str(&format!(
            "(deny file-write* (regex #\"^{}/\\.[gG][iI][tT](/.*)?$\"))\n",
            seatbelt_regex_escape(&parent)?
        ));
    }
    Ok(profile)
}

/// `path` as the literal text of a Seatbelt regular expression.
pub fn seatbelt_regex_escape(path: &Path) -> Result<String, String> {
    seatbelt_regex_escape_text(sandbox_text(path)?)
}

/// `text` as the literal text of a Seatbelt regular expression; `Err` for a
/// control character, which no profile spells as itself.
pub(crate) fn seatbelt_regex_escape_text(text: &str) -> Result<String, String> {
    refuse_control(Path::new(text), text)?;
    let mut escaped = String::new();
    for c in text.chars() {
        if ".^$*+?()[]{}|\\\"".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    Ok(escaped)
}

/// KT-2273 (R9) — a control character (a newline) breaks a Seatbelt profile.
fn refuse_control(path: &Path, text: &str) -> Result<(), String> {
    if text.chars().any(char::is_control) {
        return Err(format!(
            "{} holds a control character: Kronn cannot write it in a sandbox profile, so \
             the launch is refused. Rename it",
            crate::agents::read_only_repos::shown(path)
        ));
    }
    Ok(())
}

/// The `.git` entries (directories or files) below `root`, a few levels deep and
/// outside build output: the nested repositories of a worktree.
pub fn nested_git_entries(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten().take(5_000) {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let path = entry.path();
            if name.eq_ignore_ascii_case(".git") {
                found.push(path);
                continue;
            }
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_dir && depth > 0 && name != "node_modules" && name != "target" {
                walk(&path, depth - 1, found);
            }
        }
    }
    let mut found = Vec::new();
    walk(root, 5, &mut found);
    found
}

/// `args` with each existing `read_only` file bound read-only over itself, before
/// the namespace flags. A file that does not exist is left out: `bwrap` refuses a
/// bind whose source is missing.
pub(crate) fn bubblewrap_args_read_only(
    mut args: Vec<String>,
    read_only: &[PathBuf],
    git_under: &[PathBuf],
) -> Result<Vec<String>, String> {
    let at = args
        .iter()
        .position(|arg| arg == "--unshare-net")
        .unwrap_or(args.len());
    let mut binds = Vec::new();
    // Every nested `.git` that exists when the sandbox starts (a bind cannot stop
    // a new one from being created: Kronn's own checks cover that).
    let nested: Vec<PathBuf> = git_under
        .iter()
        .flat_map(|root| nested_git_entries(&real_path(root)))
        .collect();
    for path in read_only.iter().cloned().chain(nested) {
        let path = protected_path(&path);
        if path.exists() {
            let text = sandbox_text(&path)?.to_string();
            binds.extend(["--ro-bind".to_string(), text.clone(), text]);
        }
    }
    args.splice(at..at, binds);
    Ok(args)
}

/// The Docker socket a validation of this host reaches: `DOCKER_HOST` when it
/// names a Unix socket, else the current `docker context`, else the first
/// existing socket of OrbStack, Docker Desktop, Colima or `/var/run`. A TCP
/// endpoint is refused: the sandbox opens one socket path, never the network.
pub fn host_docker_socket() -> Result<PathBuf, String> {
    let from_env = crate::core::child_env::var("DOCKER_HOST").ok();
    let from_context = || {
        crate::core::cmd::sync_cmd("docker", ChildRoute::Docker)
            .args([
                "context",
                "inspect",
                "--format",
                "{{.Endpoints.docker.Host}}",
            ])
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
    };
    let home = crate::core::child_env::var_os("HOME").map(PathBuf::from);
    docker_socket_from(from_env.as_deref(), from_context, home.as_deref(), |path| {
        path.exists()
    })
}

fn docker_socket_from(
    docker_host: Option<&str>,
    context_host: impl FnOnce() -> Option<String>,
    home: Option<&Path>,
    exists: impl Fn(&Path) -> bool,
) -> Result<PathBuf, String> {
    let unix = |host: &str| -> Result<Option<PathBuf>, String> {
        match host.strip_prefix("unix://") {
            Some(path) if !path.is_empty() => Ok(Some(PathBuf::from(path))),
            _ if host.trim().is_empty() => Ok(None),
            _ => Err(format!(
                "Docker is configured on {host}, not a local Unix socket: validations can only reach a socket"
            )),
        }
    };
    if let Some(host) = docker_host.filter(|host| !host.trim().is_empty()) {
        if let Some(path) = unix(host)? {
            return Ok(path);
        }
    }
    if let Some(host) = context_host() {
        if let Some(path) = unix(&host)? {
            return Ok(path);
        }
    }
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(home) = home {
        candidates.push(home.join(".orbstack/run/docker.sock"));
        candidates.push(home.join(".docker/run/docker.sock"));
        candidates.push(home.join(".colima/default/docker.sock"));
    }
    candidates.push(PathBuf::from("/var/run/docker.sock"));
    candidates
        .into_iter()
        .find(|path| exists(path))
        .ok_or_else(|| {
            "no Docker socket found on this host: start Docker (OrbStack, Docker Desktop or Colima)"
                .to_string()
        })
}

/// Why nothing can be confined on this host. `subject` is what would have run.
fn no_mechanism_reason(subject: &str) -> String {
    format!(
        "this host has no sandbox Kronn can run {subject} under (macOS Seatbelt or Linux \
         bubblewrap); worker-written code is never run unconfined"
    )
}

/// The command's only scratch space must exist before it starts: the sandbox
/// grants no other. A root or temp dir reached through a link (on the way or as
/// itself) refuses the command, since the sandbox would grant what it leads to.
fn create_temp_dir(policy: &SandboxPolicy) -> Result<(), String> {
    let refused = |path: &Path| {
        format!(
            "{} is reached through a link: the lane is not run (its write roots must be its \
             own directories)",
            path.display()
        )
    };
    for root in &policy.write_roots {
        if policy.resolved_in_place(root).is_none() {
            return Err(refused(root));
        }
    }
    let Some((_, anchor, below)) = policy.resolved_in_place(&policy.temp_dir) else {
        return Err(refused(&policy.temp_dir));
    };
    let failed = |error: std::io::Error| {
        format!(
            "cannot create the lane's temp dir {}: {error}",
            policy.temp_dir.display()
        )
    };
    // Made below the anchor without following a link, every component included.
    #[cfg(unix)]
    {
        crate::core::rooted_fd::Dir::open_path(&anchor, &below, true)
            .map(|_| ())
            .map_err(failed)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir_all(anchor.join(below)).map_err(failed)
    }
}

/// The lane's sandbox, ready to launch a Quick Exec command in a worker's tree
/// (KT-1268): the profile of [`SandboxPolicy::for_lane`] through the host's
/// [`Mechanism`], and the lane's own environment. It exists only when the host
/// has a mechanism, so holding one is the proof that a command it launches is
/// confined; without one, [`Confinement::for_worktree`] says why instead.
#[derive(Debug, Clone)]
pub struct Confinement {
    mechanism: Mechanism,
    policy: SandboxPolicy,
    lane_env: Vec<(String, OsString)>,
}

impl Confinement {
    /// KT-1771. Do not provision the worktree on a verification turn. Even
    /// ignored files and intermediate writes there must remain out of reach.
    pub fn for_verification<L: SandboxLane>(work_dir: &Path) -> Result<Self, String> {
        Self::verification_with::<L>(work_dir, Mechanism::usable_on_host()?)
    }

    fn verification_with<L: SandboxLane>(
        work_dir: &Path,
        mechanism: Mechanism,
    ) -> Result<Self, String> {
        let tree = work_dir.canonicalize().map_err(|e| e.to_string())?;
        let lane = L::for_worktree(&tree)?;
        let mut policy = SandboxPolicy::for_lane(&lane);
        policy.write_roots.retain(|root| root != &tree);
        let [target] = policy.write_roots.as_slice() else {
            return Err("verification needs a separate lane target".into());
        };
        let owner = lane
            .main_checkout()
            .ok_or("verification needs a managed worktree")?;
        if target.starts_with(&tree)
            || tree.starts_with(target)
            || !policy.temp_dir.starts_with(target)
        {
            return Err("verification needs scratch space outside the worktree".into());
        }
        // A non-Rust project may never warm a target. Start at the checkout
        // so the no-follow walk covers target/ itself, the lane and its temp
        // directory. Do not provision anything in the read-only worktree.
        crate::core::fs_guard::guarded_create_dir_all(owner, &policy.temp_dir)?;
        if target.canonicalize().as_ref().ok() != Some(target)
            || policy.temp_dir.canonicalize().as_ref().ok() != Some(&policy.temp_dir)
        {
            return Err(format!(
                "verification needs the original lane target at {}",
                target.display()
            ));
        }
        let lane_env = lane
            .verification_env()
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect();
        Ok(Self {
            mechanism,
            policy,
            lane_env,
        }
        .hiding(crate::core::home_credentials::hidden(
            None,
            crate::core::home_credentials::Reach::FullAccess,
        )))
    }

    /// The confinement of a task worktree on this host: its mechanism, once
    /// the host proved it can apply it ([`Mechanism::check_usable`]).
    ///
    /// KT-1656 — it also closes the agents' credential stores of the owner's
    /// home (`~/.gemini`, `~/.codex`, `~/.claude.json`, …): the build and the
    /// tests of a worker's tree are worker-written code, and the worker must not
    /// reach through them what its own sandbox refuses it. The shared tools'
    /// files (`~/.npmrc`, `~/.docker/config.json`) stay readable here: a package
    /// manager or the Docker CLI that a validation runs fails on a file it is
    /// refused, where the worker's shell is told what it may not run.
    pub fn for_worktree<L: SandboxLane>(work_dir: &Path) -> Result<Self, String> {
        let confinement = Self::prepared::<L>(work_dir, Some(Mechanism::usable_on_host()?))?;
        Ok(confinement.hiding(crate::core::home_credentials::hidden(
            None,
            crate::core::home_credentials::Reach::FullAccess,
        )))
    }

    /// [`Confinement::for_worktree`] with the host's mechanism and the check of
    /// its launcher injected. A mechanism that is not usable refuses before
    /// the lane is provisioned: nothing is prepared for a host that cannot
    /// confine.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_usable_mechanism<L: SandboxLane>(
        work_dir: &Path,
        mechanism: Option<Mechanism>,
        check_usable: impl FnOnce(Mechanism) -> Result<(), String>,
    ) -> Result<Self, String> {
        if let Some(mechanism) = mechanism {
            check_usable(mechanism)?;
        }
        Self::with_mechanism::<L>(work_dir, mechanism)
    }

    /// [`Confinement::for_worktree`] with the host's mechanism injected, so the
    /// refusal of a host without one is testable on any host.
    #[cfg(any(test, feature = "test-support"))]
    pub fn with_mechanism<L: SandboxLane>(
        work_dir: &Path,
        mechanism: Option<Mechanism>,
    ) -> Result<Self, String> {
        Self::prepared::<L>(work_dir, mechanism)
    }

    /// The confinement of a provisioned lane. Nothing is provisioned for a host
    /// that has no mechanism.
    fn prepared<L: SandboxLane>(
        work_dir: &Path,
        mechanism: Option<Mechanism>,
    ) -> Result<Self, String> {
        let mechanism =
            mechanism.ok_or_else(|| no_mechanism_reason("a validation of a worker's tree"))?;
        let (lane, provisioned) = L::prepare(work_dir)?;
        for warning in L::warnings(&provisioned) {
            tracing::warn!(lane = %lane.name(), "task worker lane: {warning}");
        }
        let policy = SandboxPolicy::for_lane(&lane);
        create_temp_dir(&policy)?;
        let lane_env = lane
            .env(&provisioned)
            .into_iter()
            .map(|(name, value)| (name.to_string(), value))
            .collect();
        Ok(Self {
            mechanism,
            policy,
            lane_env,
        })
    }

    pub fn mechanism(&self) -> Mechanism {
        self.mechanism
    }

    /// This confinement with `socket` reachable, for a project whose human
    /// opened Docker to its validations (KT-1433).
    pub fn with_docker_socket(mut self, socket: PathBuf) -> Self {
        self.policy.docker_socket = Some(socket);
        self
    }

    /// This confinement with `dirs` closed to the command (KT-1492), on top of
    /// what it already hides.
    pub fn hiding(mut self, dirs: Vec<PathBuf>) -> Self {
        self.policy.hidden.extend(dirs);
        self.policy.hidden.sort();
        self.policy.hidden.dedup();
        self
    }

    pub fn policy(&self) -> &SandboxPolicy {
        &self.policy
    }

    /// `probe` under the OS sandbox, with the lane's environment beneath its
    /// own: a value the probe sets (a `--target-dir` override) wins. Pure.
    pub fn wrap(&self, probe: &ProbeCommand) -> Result<ProbeCommand, String> {
        confine(
            self.mechanism,
            &self.policy,
            &ProbeCommand {
                env: beneath(&self.lane_env, probe),
                ..probe.clone()
            },
        )
    }

    /// The process that runs `probe` confined: the sealed environment of
    /// `route`, in a session of its own with no controlling terminal
    /// ([`crate::core::process_probe::detach_from_terminal`], the launcher of
    /// the lane's first build), at `probe.priority` (KT-1633). Not started.
    pub fn command(
        &self,
        probe: &ProbeCommand,
        route: ChildRoute,
    ) -> Result<tokio::process::Command, String> {
        let wrapped = self.wrap(probe)?;
        let mut command =
            crate::core::cmd::async_cmd_with(&wrapped.program, route, wrapped.priority);
        command.args(&wrapped.args).current_dir(&wrapped.cwd);
        for (name, value) in &wrapped.env {
            command.env(name, value);
        }
        crate::core::child_env::seal(command.as_std_mut(), route, &[]);
        #[cfg(unix)]
        crate::core::process_probe::detach_from_terminal(command.as_std_mut());
        Ok(command)
    }
}

/// `lane_env` beneath what `probe` sets itself: the probe's own value wins.
fn beneath(lane_env: &[(String, OsString)], probe: &ProbeCommand) -> Vec<(String, OsString)> {
    let mut env: Vec<(String, OsString)> = lane_env
        .iter()
        .filter(|(name, _)| !probe.env.iter().any(|(set, _)| set == name))
        .cloned()
        .collect();
    env.extend(probe.env.iter().cloned());
    env
}

/// KT-2024 — a command started in a worker's lane without the lane's sandbox: the
/// lane's environment over what the backend inherited, then the level's sandbox if any.
pub struct LaneOnly {
    lane_env: Vec<(String, OsString)>,
    level: Option<crate::core::trust_sandbox::LevelConfinement>,
}

impl LaneOnly {
    /// The lane of `work_dir`, provisioned as a sandboxed launch provisions it.
    pub fn for_worktree<L: SandboxLane>(
        work_dir: &Path,
        level: Option<crate::core::trust_sandbox::LevelConfinement>,
    ) -> Result<Self, String> {
        let (lane, provisioned) = L::prepare(work_dir)?;
        for warning in L::warnings(&provisioned) {
            tracing::warn!(lane = %lane.name(), "task worker lane: {warning}");
        }
        let lane_env = lane
            .unconfined_env(&provisioned)
            .into_iter()
            .map(|(name, value)| (name.to_string(), value))
            .collect();
        Ok(Self { lane_env, level })
    }

    /// Whether the sandbox of a trust level is applied on top.
    pub fn under_a_level(&self) -> bool {
        self.level.is_some()
    }
}

impl CommandConfinement for LaneOnly {
    fn command(
        &self,
        probe: &ProbeCommand,
        route: ChildRoute,
    ) -> Result<tokio::process::Command, String> {
        let probe = ProbeCommand {
            env: beneath(&self.lane_env, probe),
            ..probe.clone()
        };
        match &self.level {
            Some(level) => level.command(&probe, route),
            None => {
                let mut command =
                    crate::core::cmd::async_cmd_with(&probe.program, route, probe.priority);
                command.args(&probe.args).current_dir(&probe.cwd);
                for (name, value) in &probe.env {
                    command.env(name, value);
                }
                crate::core::child_env::seal(command.as_std_mut(), route, &[]);
                // Its own group, as the other confinements: a timeout takes the whole tree.
                #[cfg(unix)]
                crate::core::process_probe::detach_from_terminal(command.as_std_mut());
                Ok(command)
            }
        }
    }
}

/// Runs probes under the worker's sandbox, through `inner`.
pub struct SandboxedProbeRunner {
    /// `Err` when the policy could not be derived: every probe is refused.
    policy: Result<SandboxPolicy, String>,
    /// The host's usable mechanism, or why it has none. Asked when a probe
    /// runs, not when the runner is built: the check starts a process, and a
    /// runner is built on the async worker while a probe runs on a blocking one.
    mechanism: Arc<dyn Fn() -> Result<Mechanism, String> + Send + Sync>,
    inner: Arc<dyn ProbeRunner>,
}

impl SandboxedProbeRunner {
    /// The production runner of a task worktree: this host's mechanism, once
    /// proven usable ([`Mechanism::usable_on_host`], the detection a
    /// validation of a worker's tree goes through too), real child processes.
    pub fn for_worktree<L: SandboxLane>(work_dir: &Path) -> Self {
        Self::with_mechanism_check(
            SandboxPolicy::for_worktree::<L>(work_dir),
            Arc::new(Mechanism::usable_on_host),
            Arc::new(ProcessProbeRunner),
        )
    }

    pub fn new(
        policy: Result<SandboxPolicy, String>,
        mechanism: Option<Mechanism>,
        inner: Arc<dyn ProbeRunner>,
    ) -> Self {
        Self::with_mechanism_check(
            policy,
            Arc::new(move || mechanism.ok_or_else(|| no_mechanism_reason("a lane build"))),
            inner,
        )
    }

    /// [`SandboxedProbeRunner::new`] with the host's mechanism given as the
    /// check that proves it usable.
    pub fn with_mechanism_check(
        policy: Result<SandboxPolicy, String>,
        mechanism: Arc<dyn Fn() -> Result<Mechanism, String> + Send + Sync>,
        inner: Arc<dyn ProbeRunner>,
    ) -> Self {
        Self {
            policy,
            mechanism,
            inner,
        }
    }

    fn refuse(reason: String) -> ProbeOutcome {
        ProbeOutcome {
            success: false,
            detail: format!("not run: {reason}"),
        }
    }
}

impl ProbeRunner for SandboxedProbeRunner {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        self.run_cancellable(probe, &CancellationToken::new())
    }

    fn run_cancellable(&self, probe: &ProbeCommand, cancel: &CancellationToken) -> ProbeOutcome {
        let policy = match &self.policy {
            Ok(policy) => policy,
            Err(error) => {
                return Self::refuse(format!(
                    "the worker sandbox policy could not be derived: {error}"
                ));
            }
        };
        let mechanism = match (self.mechanism)() {
            Ok(mechanism) => mechanism,
            Err(reason) => return Self::refuse(reason),
        };
        if let Err(error) = create_temp_dir(policy) {
            return Self::refuse(error);
        }
        match confine(mechanism, policy, probe) {
            Ok(confined) => self.inner.run_cancellable(&confined, cancel),
            Err(error) => Self::refuse(error),
        }
    }

    fn confined(&self) -> bool {
        true
    }
}

#[cfg(any(test, feature = "test-support"))]
#[path = "task_worker_sandbox_support.rs"]
pub mod test_support;

#[cfg(test)]
#[path = "task_worker_sandbox_test.rs"]
mod task_worker_sandbox_test;
