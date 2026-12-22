//! How Kronn runs one bounded command: in a session of its own, with a deadline,
//! a cancellation and the end of its output. The lane's smoke check, the warm
//! lane's builds and the worker sandbox go through it.

use std::ffi::OsString;
use std::io::Read;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

use crate::core::background_priority::Priority;

/// What a failed probe's reason keeps of the command's output.
const PROBE_DETAIL_BYTES: usize = 300;

/// KT-2226 — how long a probe's output is waited for once the probe ended: a
/// process it left in another session can keep the pipes open for ever.
const PROBE_DRAIN_GRACE: Duration = Duration::from_secs(5);

/// KT-1736 — how many error lines a failed probe keeps from the START of its
/// output. The last [`PROBE_DETAIL_BYTES`] of a `cargo` build are its epilogue
/// (`warning: build failed, waiting for other jobs`); the compiler's own message
/// is far above them.
const PROBE_FIRST_ERROR_LINES: usize = 8;

/// A kept error line is clipped to this many characters (a `cc` command line is
/// several kilobytes; its end names the file that failed).
const PROBE_ERROR_LINE_CHARS: usize = 400;

/// The longest line the scanner buffers; the rest of a longer one is dropped.
const PROBE_SCANNED_LINE_BYTES: usize = 16 * 1024;

/// A bounded command of the smoke check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeCommand {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, OsString)>,
    pub timeout: Duration,
    /// KT-1633: how urgently the command wants the CPU. Every runner applies it
    /// (the plain one and, beneath the OS sandbox, the confined one), so a
    /// worker's build yields to the owner's applications whichever way it runs.
    pub priority: Priority,
    /// KT-1649: start from an empty environment and give the command only
    /// `env`, instead of the sealed environment its route inherits. For a
    /// command that must not see the host's registry settings or tokens
    /// (`NPM_CONFIG_*`, a user-level credential variable).
    pub clean_env: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeOutcome {
    pub success: bool,
    /// Trailing output (success) or the failure's diagnostic.
    pub detail: String,
}

/// How the smoke check runs a command; injectable so both outcomes are testable.
pub trait ProbeRunner: Send + Sync {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome;

    /// [`ProbeRunner::run`] that stops the command when `cancel` fires,
    /// reporting a failure. A runner that cannot interrupt a probe keeps this
    /// default and simply runs it to its end.
    fn run_cancellable(&self, probe: &ProbeCommand, cancel: &CancellationToken) -> ProbeOutcome {
        let _ = cancel;
        self.run(probe)
    }

    /// Whether every command this runner starts runs under the worker's sandbox
    /// profile (KT-1255, `core::task_worker_sandbox`). The plain process runner
    /// does not: it is for Kronn's own commands, never for a lane's build.
    fn confined(&self) -> bool {
        false
    }
}

/// Runs probes as real child processes with the sealed Kronn environment plus
/// the lane's own variables.
pub struct ProcessProbeRunner;

impl ProbeRunner for ProcessProbeRunner {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        self.run_cancellable(probe, &CancellationToken::new())
    }

    fn run_cancellable(&self, probe: &ProbeCommand, cancel: &CancellationToken) -> ProbeOutcome {
        run_process(probe, cancel, false)
    }
}

/// [`ProcessProbeRunner`] that also ends the command's session when it exits: its
/// process group and, on macOS and Linux, every other member of its session (a
/// child that moved to a group of its own) are killed before it is reaped
/// (KT-1727, the integration seed's builds). A child that made a session of its
/// own (`setsid`) escapes.
pub struct SessionEndingProbeRunner;

impl ProbeRunner for SessionEndingProbeRunner {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        self.run_cancellable(probe, &CancellationToken::new())
    }

    fn run_cancellable(&self, probe: &ProbeCommand, cancel: &CancellationToken) -> ProbeOutcome {
        run_process(probe, cancel, true)
    }
}

fn run_process(
    probe: &ProbeCommand,
    cancel: &CancellationToken,
    end_session: bool,
) -> ProbeOutcome {
    #[cfg(not(unix))]
    let _ = end_session;
    let failure = |detail: String| ProbeOutcome {
        success: false,
        detail,
    };
    let mut command = crate::core::cmd::sync_cmd_with(
        &probe.program,
        crate::core::child_env::ChildRoute::Tool,
        probe.priority,
    );
    command.args(&probe.args).current_dir(&probe.cwd);
    if probe.clean_env {
        command.env_clear();
    }
    for (name, value) in &probe.env {
        command.env(name, value);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    detach_from_terminal(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return failure(format!("cannot start `{}`: {error}", probe.program)),
    };
    let stdout = child.stdout.take().map(|pipe| drain_output(pipe, false));
    let stderr = child.stderr.take().map(|pipe| drain_output(pipe, true));
    let deadline = Instant::now() + probe.timeout;
    let mut cancelled = false;
    let status = loop {
        // Reaped only once its session is ended: the unreaped leader keeps the ids.
        #[cfg(unix)]
        let exited = !end_session || exited_unreaped(&child);
        #[cfg(not(unix))]
        let exited = true;
        if exited {
            #[cfg(unix)]
            if end_session {
                end_session_of(&child);
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(error) => return failure(format!("cannot wait for the probe: {error}")),
            }
        }
        let stop = cancel.is_cancelled() || Instant::now() >= deadline;
        if stop {
            #[cfg(unix)]
            if end_session {
                end_session_of(&child);
            }
            kill_process_tree(&mut child);
            cancelled = cancel.is_cancelled();
            break None;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    // KT-2226 — the pipes close when the last process holding them exits, and
    // one the probe started in a session of its own outlives it: waiting for
    // that end would hold the caller (a lane warm-up) with no process of its
    // own left. The output is waited for a short while after the probe ended;
    // past that the reader is left behind and the probe reports what it read
    // until then (its exit status still decides the outcome).
    let drained_by = Instant::now() + PROBE_DRAIN_GRACE;
    let collect = |drain: Option<Drain>| {
        drain
            .map(|drain| drain.collect(drained_by))
            .unwrap_or_default()
    };
    let (stdout, stderr) = (collect(stdout), collect(stderr));
    let first_errors = stderr.first_errors;
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).trim().to_string();
    let (stdout, stderr) = (text(stdout.tail), text(stderr.tail));
    let detail = if stderr.is_empty() { stdout } else { stderr };
    let detail = detail.split_whitespace().collect::<Vec<_>>().join(" ");
    match status {
        Some(status) if status.success() => ProbeOutcome {
            success: true,
            detail,
        },
        Some(status) => failure(format!(
            "exited with {status}: {}",
            failure_detail(&first_errors, &detail)
        )),
        None if cancelled => failure("cancelled".to_string()),
        None => failure(format!("timed out after {}s", probe.timeout.as_secs())),
    }
}

/// Start `command` in a session of its own (KT-1255).
///
/// The session leader is also the leader of a fresh process group, so a
/// timeout or a cancel takes `cargo`'s `rustc` children with it instead of
/// leaving them compiling (`kill_process_tree`). And, unlike a bare
/// `process_group(0)` — which stays in the backend's session — the command has
/// no controlling terminal: a worker-written `build.rs` cannot open `/dev/tty`
/// and push keystrokes into the operator's shell (`TIOCSTI`) when the backend
/// runs in a terminal. `setsid` must not follow `setpgid` (a group leader
/// cannot create a session), so this replaces `process_group`, never adds to it.
#[cfg(unix)]
pub fn detach_from_terminal(command: &mut std::process::Command) {
    // SAFETY: the hook only calls `setsid`, which is async-signal-safe, and
    // touches no memory of the parent.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(command, || {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Kill the probe and everything it started (it leads its own session and
/// process group), then reap it.
fn kill_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    kill_process_group(child);
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(unix)]
fn kill_process_group(child: &std::process::Child) {
    // SAFETY: `killpg` takes a plain process-group id; the child is the
    // leader of the group it was spawned into.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
    }
}

/// Kill the child's process group, then every process left in its session.
#[cfg(unix)]
fn end_session_of(child: &std::process::Child) {
    let session = child.id() as libc::pid_t;
    kill_process_group(child);
    // A member may fork while it is killed: a few rounds, until none is left.
    for _ in 0..20 {
        let members: Vec<libc::pid_t> = session_members(session)
            .into_iter()
            .filter(|pid| *pid != session)
            .collect();
        if members.is_empty() {
            break;
        }
        for pid in members {
            // SAFETY: `getsid` reads, `kill` signals a plain pid; read again just
            // before the kill, so a pid reused since the listing is not hit.
            unsafe {
                if libc::getsid(pid) == session {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The live processes of session `session`.
#[cfg(target_os = "macos")]
fn session_members(session: libc::pid_t) -> Vec<libc::pid_t> {
    // SAFETY: a null buffer asks for the count; the second call fills the
    // buffer it is given, of the size it is told.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    let mut pids: Vec<libc::pid_t> = vec![0; count as usize + 64];
    let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: as above.
    let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate((filled.max(0) as usize).min(pids.len()));
    // SAFETY: `getsid` only reads the session of a pid.
    pids.retain(|pid| *pid > 0 && unsafe { libc::getsid(*pid) } == session);
    pids
}

#[cfg(target_os = "linux")]
fn session_members(session: libc::pid_t) -> Vec<libc::pid_t> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<libc::pid_t>().ok())
        // SAFETY: `getsid` only reads the session of a pid.
        .filter(|pid| unsafe { libc::getsid(*pid) } == session)
        .collect()
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn session_members(_session: libc::pid_t) -> Vec<libc::pid_t> {
    Vec::new()
}

/// Has the child exited, left unreaped (`WNOWAIT`)? A failed `waitid` (other
/// than an interrupted one, retried) says yes, so the wait that follows reports it.
#[cfg(unix)]
fn exited_unreaped(child: &std::process::Child) -> bool {
    loop {
        // SAFETY: `waitid` only writes the zeroed `siginfo_t` it is given.
        let (status, info) = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let status = libc::waitid(
                libc::P_PID,
                child.id() as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            );
            (status, info)
        };
        if status == 0 {
            // SAFETY: `si_pid` reads the field `waitid` filled.
            return unsafe { info.si_pid() } != 0;
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return true;
        }
    }
}

/// What a probe's pipe held: its last [`PROBE_DETAIL_BYTES`] and, when scanned,
/// the first error lines it printed (KT-1736).
#[derive(Default)]
struct Captured {
    tail: Vec<u8>,
    first_errors: Vec<String>,
}

/// Whether `line` reports an error: a compiler's (`clang: error:`, `error[E…]`,
/// `fatal error:`), cargo's (`error: failed to run custom build command`), a
/// build script's (`error occurred in cc-rs`) or a panic. A mere mention of the
/// word (`std::error::Error` in a warning) is not one.
fn is_error_line(line: &str) -> bool {
    let line = line.trim().to_ascii_lowercase();
    line.starts_with("error")
        || line.contains(": error")
        || line.contains("fatal error")
        || line.contains("error occurred")
        || line.contains("panicked at")
}

/// `line` on one line, clipped to [`PROBE_ERROR_LINE_CHARS`] around an ellipsis
/// that keeps both its start and its end.
fn clip_error_line(line: &str) -> String {
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= PROBE_ERROR_LINE_CHARS {
        return line;
    }
    let head = PROBE_ERROR_LINE_CHARS * 5 / 8;
    let end = PROBE_ERROR_LINE_CHARS - head;
    format!(
        "{} … {}",
        chars[..head].iter().collect::<String>(),
        chars[chars.len() - end..].iter().collect::<String>()
    )
}

/// The reason of a failed probe: its first error lines (those its last output
/// does not already show), then its last output.
fn failure_detail(first_errors: &[String], tail: &str) -> String {
    let missing: Vec<&str> = first_errors
        .iter()
        .map(String::as_str)
        .filter(|line| !tail.contains(line))
        .collect();
    if missing.is_empty() {
        return tail.to_string();
    }
    format!(
        "first errors: {} | last output: {tail}",
        missing.join(" | ")
    )
}

/// What a pipe's reader has kept so far: the [`Captured`] output, and the line
/// it is in the middle of (scanned for an error once it ends).
#[derive(Default)]
struct Draining {
    captured: Captured,
    pending: Vec<u8>,
}

impl Draining {
    /// The line under way ends: keep it when it reports an error.
    fn flush(&mut self) {
        if self.captured.first_errors.len() < PROBE_FIRST_ERROR_LINES {
            let text = String::from_utf8_lossy(&self.pending);
            if is_error_line(&text) {
                self.captured.first_errors.push(clip_error_line(&text));
            }
        }
        self.pending.clear();
    }
}

/// A pipe being read on a thread of its own. KT-2226 — the reader writes into a
/// buffer shared with the probe, so what it read is there even when the pipe
/// never ends (a process the probe left behind holds it open).
struct Drain {
    shared: std::sync::Arc<std::sync::Mutex<Draining>>,
    reader: std::thread::JoinHandle<()>,
    scan_errors: bool,
}

impl Drain {
    /// The output read by `by`: all of it when the pipe ended by then, what was
    /// read so far otherwise (the reader is left behind, its pipe still open).
    fn collect(self, by: Instant) -> Captured {
        while !self.reader.is_finished() && Instant::now() < by {
            std::thread::sleep(Duration::from_millis(10));
        }
        let ended = self.reader.is_finished();
        if ended {
            let _ = self.reader.join();
        }
        let mut draining = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // A pipe still open may be mid-line: that line is as far as it got.
        if !ended && self.scan_errors && !draining.pending.is_empty() {
            draining.flush();
        }
        std::mem::take(&mut draining.captured)
    }
}

/// Read a pipe to its end, keeping the last [`PROBE_DETAIL_BYTES`] and, when
/// `scan_errors`, the first [`PROBE_FIRST_ERROR_LINES`] error lines.
fn drain_output<R: Read + Send + 'static>(mut pipe: R, scan_errors: bool) -> Drain {
    let shared = std::sync::Arc::new(std::sync::Mutex::new(Draining::default()));
    let reader = std::thread::spawn({
        let shared = shared.clone();
        move || {
            let mut chunk = [0u8; 4096];
            while let Ok(read) = pipe.read(&mut chunk) {
                if read == 0 {
                    break;
                }
                let mut draining = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let tail = &mut draining.captured.tail;
                tail.extend_from_slice(&chunk[..read]);
                if tail.len() > PROBE_DETAIL_BYTES {
                    let excess = tail.len() - PROBE_DETAIL_BYTES;
                    tail.drain(..excess);
                }
                if !scan_errors {
                    continue;
                }
                for &byte in &chunk[..read] {
                    if byte == b'\n' {
                        draining.flush();
                    } else if draining.pending.len() < PROBE_SCANNED_LINE_BYTES {
                        draining.pending.push(byte);
                    }
                }
            }
            let mut draining = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if scan_errors && !draining.pending.is_empty() {
                draining.flush();
            }
        }
    });
    Drain {
        shared,
        reader,
        scan_errors,
    }
}

#[cfg(test)]
#[path = "process_probe_test.rs"]
mod process_probe_test;
