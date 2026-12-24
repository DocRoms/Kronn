//! KT-1266 — what a task worker started must not outlive its dispatch.
//!
//! The agent is its own process-group leader and its group is signalled when
//! its run ends, but a worker's shell commands do not all stay in that group:
//! a backend or a Vite started from the agent's shell tool runs in a group of
//! its own and kept listening on the lane's ports after the turn, the sandbox
//! denying the worker the signal to stop it. Process groups are therefore the
//! wrong handle.
//!
//! Every process of a worker's run inherits [`DISPATCH_ENV`] (the id of the
//! dispatch job, set at launch by `core::child_env`), and so does everything
//! it starts, wherever it moves in the process tree. When the dispatch ends
//! the processes carrying that id are stopped, and so is a descendant of one
//! that cleared its environment — but only one still in the session of the
//! tagged process it descends from. A daemon the worker happened to start
//! first (a tmux server, `ollama serve`, a gradle daemon) carries the tag and
//! adopts children that are not the worker's; those are born in sessions of
//! their own and are left alone.
//!
//! A process is signalled only after its start time is compared with the one
//! seen in the snapshot (a pid the system reused is never touched), and its
//! tag or session is checked again right before each signal. A process that
//! copies the variable into something it launches for the operator (a direnv
//! `.envrc` that exports it, say) makes that thing the worker's: it is
//! stopped with the dispatch.

use crate::core::agent_orphans::start_stamp;
pub use crate::core::dispatch_identity::{
    audit_run_tag, audit_run_tag_in, instance_id, legacy_audit_run_tag, DISPATCH_ENV,
};

/// Stop what an audit run's agents left, under both tag forms. `reap` stops
/// the processes of one tag (see [`reap_dispatch`]); the reports are merged.
pub fn reap_audit_run(audit_run_id: &str, reap: &dyn Fn(&str) -> ReapReport) -> ReapReport {
    reap(&audit_run_tag(audit_run_id)).merged(reap(&legacy_audit_run_tag(audit_run_id)))
}

/// What one reap found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReapReport {
    /// Processes that were signalled.
    pub signalled: usize,
    /// Processes still alive after SIGKILL (not expected; logged by the caller).
    pub survivors: Vec<u32>,
    /// The process table could not be read: nothing is known of what runs.
    pub unverified: bool,
    /// Linux: only hidden children of the backend outside the run left it
    /// `unverified`. One is the dispatch's only if it is its agent (KT-2118).
    pub unverified_beside_run: bool,
}

impl ReapReport {
    /// Something of the run may still be alive, or could not be looked for.
    pub fn may_still_run(&self) -> bool {
        self.unverified || !self.survivors.is_empty()
    }

    /// What two reaps of the same run found, together.
    pub fn merged(mut self, other: ReapReport) -> ReapReport {
        self.signalled += other.signalled;
        for pid in other.survivors {
            if !self.survivors.contains(&pid) {
                self.survivors.push(pid);
            }
        }
        self.unverified_beside_run = (self.unverified_beside_run || !self.unverified)
            && (other.unverified_beside_run || !other.unverified)
            && (self.unverified || other.unverified);
        self.unverified |= other.unverified;
        self
    }

    /// Note `in_run` processes tied to the run and `beside` hidden children of
    /// the backend outside it that could not be checked.
    #[cfg(any(unix, any(test, feature = "test-support")))]
    fn note_unverifiable(&mut self, in_run: usize, beside: usize) {
        if in_run + beside > 0 {
            self.unverified_beside_run =
                (self.unverified_beside_run || !self.unverified) && in_run == 0;
            self.unverified = true;
        }
    }
}

/// One row of the process table.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ProcessRow {
    pid: u32,
    ppid: u32,
    /// The process's session; `None` when it cannot be read.
    sid: Option<u32>,
    /// `agent_orphans::start_stamp` at the time of the snapshot.
    stamp: Option<String>,
    /// The process's environment names `DISPATCH_ENV=<this dispatch>`.
    tagged: bool,
    /// A live process of this user whose environment the kernel withheld (it
    /// is not dumpable, or runs under other credentials): its tag is unknown.
    hidden: bool,
}

/// Why a process is taken as the run's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Claim {
    /// Its environment carries the dispatch id.
    Tagged,
    /// It descends from a taken process and shares that process's session.
    Session(u32),
}

/// A process chosen for the reap, with what identifies it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Target {
    pid: u32,
    stamp: String,
    claim: Claim,
}

/// The processes of a dispatch's run, from a process table: every one carrying
/// its id, and the untagged descendants that stayed in the session of the taken
/// process they descend from. Never `own_pid` nor pid 1, nor a process whose
/// identity could not be read (it could not be told from its successor).
fn run_processes(rows: &[ProcessRow], own_pid: u32) -> Vec<Target> {
    let eligible = |row: &ProcessRow| row.pid > 1 && row.pid != own_pid && row.stamp.is_some();
    let mut found: Vec<Target> = Vec::new();
    // The session each found process anchors its descendants to.
    let mut anchors: Vec<Option<u32>> = Vec::new();
    for row in rows.iter().filter(|row| row.tagged && eligible(row)) {
        found.push(Target {
            pid: row.pid,
            stamp: row.stamp.clone().unwrap_or_default(),
            claim: Claim::Tagged,
        });
        anchors.push(row.sid);
    }
    let mut index = 0;
    while index < found.len() {
        let parent = found[index].pid;
        let anchor = anchors[index];
        index += 1;
        let Some(anchor) = anchor else { continue };
        for row in rows {
            if row.ppid != parent
                || !eligible(row)
                || row.sid != Some(anchor)
                || found.iter().any(|target| target.pid == row.pid)
            {
                continue;
            }
            found.push(Target {
                pid: row.pid,
                stamp: row.stamp.clone().unwrap_or_default(),
                claim: Claim::Session(anchor),
            });
            anchors.push(Some(anchor));
        }
    }
    found
}

/// KT-2229 — what the process table says of a silent run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunCommand {
    /// A command started after the run's last sign of life still runs.
    Running,
    /// None does.
    Absent,
    /// This system does not tell which processes are the run's.
    Unknown,
}

/// What an agent starts with itself (its helpers, its MCP servers) starts
/// within this of its first process, and is no command.
const LAUNCH_SET_SECS: i64 = 60;

fn command_since(started: &[i64], last_signal: i64) -> RunCommand {
    let Some(first) = started.iter().min() else {
        return RunCommand::Absent;
    };
    if started
        .iter()
        .any(|at| *at > last_signal && *at > first + LAUNCH_SET_SECS)
    {
        RunCommand::Running
    } else {
        RunCommand::Absent
    }
}

/// The start time a process stamp holds, in Unix seconds. `boot` is the host's.
fn stamp_started_at(stamp: &str, boot: Option<(i64, i64)>) -> Option<i64> {
    if let Some(bsd) = stamp.strip_prefix("bsd:") {
        return bsd.split('.').next()?.parse().ok();
    }
    let ticks: i64 = stamp
        .strip_prefix("proc:")?
        .rsplit(':')
        .next()?
        .parse()
        .ok()?;
    let (booted_at, ticks_per_sec) = boot?;
    Some(booted_at + ticks / ticks_per_sec.max(1))
}

/// Linux: when the host booted and its clock ticks per second.
#[cfg(unix)]
fn boot_clock() -> Option<(i64, i64)> {
    #[cfg(target_os = "linux")]
    {
        let stat = std::fs::read_to_string("/proc/stat").ok()?;
        let booted_at = stat
            .lines()
            .find_map(|line| line.strip_prefix("btime "))?
            .trim()
            .parse()
            .ok()?;
        // SAFETY: a plain query of a system constant.
        let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
        Some((booted_at, ticks))
    }
    #[cfg(not(target_os = "linux"))]
    None
}

/// KT-2229 — whether `dispatch_job_id`'s run still runs a command it started
/// after `last_signal` (Unix seconds). Blocking.
#[cfg(unix)]
pub fn running_command(dispatch_job_id: &str, last_signal: i64) -> RunCommand {
    let Some(table) = process_table(dispatch_job_id) else {
        return RunCommand::Unknown;
    };
    let targets = run_processes(&table.rows, std::process::id());
    let boot = boot_clock();
    let started: Vec<i64> = targets
        .iter()
        .filter_map(|target| stamp_started_at(&target.stamp, boot))
        .collect();
    if started.is_empty() && !targets.is_empty() {
        return RunCommand::Unknown;
    }
    command_since(&started, last_signal)
}

#[cfg(not(unix))]
pub fn running_command(_dispatch_job_id: &str, _last_signal: i64) -> RunCommand {
    RunCommand::Unknown
}

/// Parse `ps axeww -o pid=,ppid=,command=` output (platforms without `/proc`
/// nor libproc). The environment follows the command on the same line; the
/// dispatch id is matched as a whole token so one id never matches another
/// that it prefixes. Session and start stamp are not in that output.
///
/// An environment value may hold a newline (an exported shell function does):
/// the lines that do not open with two numbers continue the previous process.
#[cfg(any(
    any(test, feature = "test-support"),
    not(any(target_os = "linux", target_os = "macos"))
))]
fn parse_process_table(output: &str, dispatch_job_id: &str) -> Vec<ProcessRow> {
    let needle = format!("{DISPATCH_ENV}={dispatch_job_id}");
    let mut rows: Vec<ProcessRow> = Vec::new();
    for line in output.lines() {
        let mut fields = line.split_whitespace();
        let ids = fields
            .next()
            .and_then(|pid| pid.parse::<u32>().ok())
            .zip(fields.next().and_then(|ppid| ppid.parse::<u32>().ok()));
        match ids {
            Some((pid, ppid)) => rows.push(ProcessRow {
                pid,
                ppid,
                sid: None,
                stamp: None,
                tagged: carries_token(line, &needle),
                hidden: false,
            }),
            None => {
                if let Some(last) = rows.last_mut() {
                    last.tagged |= carries_token(line, &needle);
                }
            }
        }
    }
    rows
}

#[cfg(any(
    any(test, feature = "test-support"),
    not(any(target_os = "linux", target_os = "macos"))
))]
fn carries_token(line: &str, needle: &str) -> bool {
    line.match_indices(needle).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + needle.len()..].chars().next();
        before.is_none_or(char::is_whitespace) && after.is_none_or(char::is_whitespace)
    })
}

/// The session a process belongs to; `None` when it is gone or unreadable.
#[cfg(unix)]
fn session_of(pid: u32) -> Option<u32> {
    // SAFETY: a plain query about another process; failure is `-1`.
    let sid = unsafe { libc::getsid(pid as libc::pid_t) };
    (sid > 0).then_some(sid as u32)
}

/// The process's environment names this dispatch, read now.
#[cfg(target_os = "linux")]
fn carries_tag(pid: u32, dispatch_job_id: &str) -> bool {
    let needle = format!("{DISPATCH_ENV}={dispatch_job_id}");
    std::fs::read(format!("/proc/{pid}/environ"))
        .is_ok_and(|environ| environ.split(|b| *b == 0).any(|e| e == needle.as_bytes()))
}

#[cfg(target_os = "macos")]
fn carries_tag(pid: u32, dispatch_job_id: &str) -> bool {
    let needle = format!("{DISPATCH_ENV}={dispatch_job_id}");
    macos_procargs(pid as libc::pid_t)
        .is_some_and(|raw| procargs_environment(&raw).contains(&needle.as_bytes()))
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn carries_tag(pid: u32, dispatch_job_id: &str) -> bool {
    crate::core::cmd::sync_tool_cmd("ps")
        .args(["eww", "-p", &pid.to_string(), "-o", "pid=,ppid=,command="])
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|output| {
            output.status.success()
                && parse_process_table(&String::from_utf8_lossy(&output.stdout), dispatch_job_id)
                    .iter()
                    .any(|row| row.tagged)
        })
}

/// The process table: each process with its parent, session, start stamp and
/// whether its environment carries this dispatch's id.
#[derive(Debug, Default)]
struct ProcessTable {
    rows: Vec<ProcessRow>,
    /// Processes of this user that exist but whose parent could not be read (a
    /// `hidepid` mount, a restricted `/proc`): one of them may be the run's,
    /// and it cannot be told.
    unreadable: usize,
    /// Even the backend's own environment could not be read back: no hidden
    /// row can be ruled out.
    restricted: bool,
}

impl ProcessTable {
    #[cfg(unix)]
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    fn of(rows: Vec<ProcessRow>) -> Self {
        Self {
            rows,
            unreadable: 0,
            restricted: false,
        }
    }

    /// The processes that may be the run's but could not be checked: those tied
    /// to the run, then the hidden children of the backend outside it.
    #[cfg(any(unix, any(test, feature = "test-support")))]
    fn unverifiable(&self, targets: &[Target], own_pid: u32) -> (usize, usize) {
        let (in_run, beside) = hidden_kin(&self.rows, targets, own_pid, self.restricted);
        (self.unreadable + in_run, beside)
    }
}

/// Hidden rows that may be the run's: a descendant of a run process that the
/// session rule did not take (a daemon it started), then a descendant of the
/// backend outside the run (its agent, if hidden). Any other hidden process of
/// this user (`(sd-pam)`, an `ssh-agent`) was not started from the run's tree.
/// Under a restricted `/proc` every hidden row counts as the run's.
#[cfg(any(unix, any(test, feature = "test-support")))]
fn hidden_kin(
    rows: &[ProcessRow],
    targets: &[Target],
    own_pid: u32,
    restricted: bool,
) -> (usize, usize) {
    let parent_of = |pid: u32| rows.iter().find(|row| row.pid == pid).map(|row| row.ppid);
    let is_run = |pid: u32| targets.iter().any(|target| target.pid == pid);
    let (mut in_run, mut beside) = (0, 0);
    for row in rows.iter().filter(|row| row.hidden && !is_run(row.pid)) {
        if restricted {
            in_run += 1;
            continue;
        }
        let mut parent = row.ppid;
        // Bounded: a pid reused mid-scan can make the chain loop.
        for _ in 0..rows.len() {
            if is_run(parent) {
                in_run += 1;
                break;
            }
            if parent == own_pid {
                beside += 1;
                break;
            }
            match parent_of(parent) {
                Some(next) if parent > 1 => parent = next,
                _ => break,
            }
        }
    }
    (in_run, beside)
}

/// State and parent from `/proc/<pid>/stat`. The command (field 2) may hold
/// spaces and parentheses: the fields are read after its last ')'.
#[cfg(any(target_os = "linux", any(test, feature = "test-support")))]
fn parse_stat(stat: &str) -> Option<(char, u32)> {
    let mut fields = stat.rsplit_once(')')?.1.split_whitespace();
    let state = fields.next()?.chars().next()?;
    let ppid = fields.next()?.parse::<u32>().ok()?;
    Some((state, ppid))
}

/// A zombie (or dead) process has exited: nothing of it runs, its
/// environment is gone (the kernel refuses to read it) and its parent reaps it.
#[cfg(any(target_os = "linux", any(test, feature = "test-support")))]
fn has_exited(state: char) -> bool {
    matches!(state, 'Z' | 'X' | 'x')
}

/// An unreadable `/proc` entry matters only if it could be this user's: every
/// agent runs as the backend's own user, and another user's processes are
/// always unreadable to it.
#[cfg(any(target_os = "linux", any(test, feature = "test-support")))]
fn could_be_ours(owner_uid: Option<u32>, own_uid: u32) -> bool {
    owner_uid.is_none_or(|uid| uid == own_uid)
}

/// The process ended while it was being read.
#[cfg(target_os = "linux")]
fn vanished(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound || error.raw_os_error() == Some(libc::ESRCH)
}

/// The process table; `None` when it cannot be read at all.
#[cfg(target_os = "linux")]
fn process_table(dispatch_job_id: &str) -> Option<ProcessTable> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: a plain query of the caller's own uid.
    let own_uid = unsafe { libc::geteuid() };
    let needle = format!("{DISPATCH_ENV}={dispatch_job_id}");
    let stat_of = |path: &std::path::Path| std::fs::read_to_string(path.join("stat"));
    let mut table = ProcessTable {
        restricted: std::fs::read(format!("/proc/{}/environ", std::process::id())).is_err(),
        ..ProcessTable::default()
    };
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let path = entry.path();
        let owner = match entry.metadata() {
            Ok(meta) => Some(meta.uid()),
            Err(error) if vanished(&error) => continue,
            Err(_) => None,
        };
        let ours = could_be_ours(owner, own_uid);
        let Some((state, ppid)) = (match stat_of(&path) {
            Ok(stat) => parse_stat(&stat),
            Err(error) if vanished(&error) => continue,
            Err(_) => None,
        }) else {
            // Without its parent the process cannot be followed either.
            if ours {
                table.unreadable += 1;
            }
            continue;
        };
        if has_exited(state) {
            continue;
        }
        let (tagged, hidden) = match std::fs::read(path.join("environ")) {
            Ok(environ) => (
                environ.split(|b| *b == 0).any(|e| e == needle.as_bytes()),
                false,
            ),
            Err(error) if vanished(&error) => continue,
            // It may have exited since its `stat` was read.
            Err(_) => match stat_of(&path).ok().as_deref().and_then(parse_stat) {
                Some((state, _)) if !has_exited(state) => (false, ours),
                _ => continue,
            },
        };
        table.rows.push(ProcessRow {
            pid,
            ppid,
            sid: session_of(pid),
            stamp: start_stamp(pid),
            tagged,
            hidden,
        });
    }
    Some(table)
}

/// No subprocess: the kernel's own answer, which also works where `ps` may not
/// be executed (the same reasoning as `agent_orphans::start_stamp`).
#[cfg(target_os = "macos")]
fn process_table(dispatch_job_id: &str) -> Option<ProcessTable> {
    // SAFETY: a null buffer only asks for the number of pids.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return None;
    }
    let mut pids = vec![0 as libc::pid_t; count as usize + 64];
    let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: the buffer is `bytes` long; the call returns the pids it wrote.
    let written = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    if written <= 0 {
        return None;
    }
    pids.truncate(written as usize);
    let mut rows = Vec::with_capacity(pids.len());
    for pid in pids.into_iter().filter(|pid| *pid > 0) {
        // SAFETY: a zeroed plain-data struct of exactly the size passed.
        let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTBSDINFO,
                0,
                &mut info as *mut _ as *mut libc::c_void,
                size,
            )
        };
        if got != size {
            continue; // gone since the listing
        }
        rows.push(ProcessRow {
            pid: pid as u32,
            ppid: info.pbi_ppid,
            sid: session_of(pid as u32),
            stamp: start_stamp(pid as u32),
            tagged: carries_tag(pid as u32, dispatch_job_id),
            hidden: false,
        });
    }
    Some(ProcessTable::of(rows))
}

/// `KERN_PROCARGS2` of a process of the same user; `None` for any other.
#[cfg(target_os = "macos")]
fn macos_procargs(pid: libc::pid_t) -> Option<Vec<u8>> {
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut size: libc::size_t = 0;
    // SAFETY: a null buffer only asks for the size.
    let sized = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if sized != 0 || size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size];
    // SAFETY: `buffer` is `size` bytes long; `size` is updated to what was written.
    let read = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return None;
    }
    buffer.truncate(size);
    Some(buffer)
}

/// The environment strings of a `KERN_PROCARGS2` buffer: `argc`, the
/// executable path, NUL padding, `argc` arguments, then the environment.
#[cfg(any(target_os = "macos", any(test, feature = "test-support")))]
fn procargs_environment(raw: &[u8]) -> Vec<&[u8]> {
    let Some((argc, mut rest)) = raw.split_first_chunk::<4>() else {
        return Vec::new();
    };
    let argc = i32::from_ne_bytes(*argc).max(0);
    fn skip_string(rest: &mut &[u8]) {
        let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        *rest = &rest[(end + 1).min(rest.len())..];
    }
    skip_string(&mut rest); // the executable path
    while rest.first() == Some(&0) {
        rest = &rest[1..];
    }
    for _ in 0..argc {
        skip_string(&mut rest);
    }
    rest.split(|b| *b == 0)
        .filter(|entry| !entry.is_empty())
        .collect()
}

#[cfg(all(unix, not(any(target_os = "linux", target_os = "macos"))))]
fn process_table(dispatch_job_id: &str) -> Option<ProcessTable> {
    // BSD syntax: `e` appends the environment to the command; `ww` lifts the
    // width limit.
    let output = crate::core::cmd::sync_tool_cmd("ps")
        .args(["axeww", "-o", "pid=,ppid=,command="])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let mut rows = parse_process_table(&String::from_utf8_lossy(&output.stdout), dispatch_job_id);
    for row in &mut rows {
        row.sid = session_of(row.pid);
        row.stamp = start_stamp(row.pid);
    }
    Some(ProcessTable::of(rows))
}

#[cfg(unix)]
fn is_alive(pid: u32) -> bool {
    // SAFETY: signal 0 only checks that the process exists.
    let exists = match unsafe { libc::kill(pid as libc::pid_t, 0) } {
        0 => true,
        _ => std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM),
    };
    exists && !is_zombie(pid)
}

/// A process that has died and waits to be reaped by its parent is gone for
/// our purpose (macOS already answers ESRCH to the stamp read for those).
#[cfg(target_os = "linux")]
fn is_zombie(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| parse_stat(&stat))
        .is_some_and(|(state, _)| has_exited(state))
}

#[cfg(all(unix, not(target_os = "linux")))]
fn is_zombie(_pid: u32) -> bool {
    false
}

/// The target is still the process that was seen: same start time, and still
/// what made it the run's (the tag in its environment, or its session).
#[cfg(unix)]
fn is_still_ours(target: &Target, dispatch_job_id: &str) -> bool {
    if start_stamp(target.pid).as_deref() != Some(target.stamp.as_str()) {
        return false;
    }
    match target.claim {
        Claim::Tagged => carries_tag(target.pid, dispatch_job_id),
        Claim::Session(sid) => session_of(target.pid) == Some(sid),
    }
}

/// Signal what is still ours; the ones that were signalled.
#[cfg(unix)]
fn signal_verified<'a>(
    targets: &'a [Target],
    dispatch_job_id: &str,
    signal: libc::c_int,
) -> Vec<&'a Target> {
    let mut sent = Vec::new();
    for target in targets {
        if !is_still_ours(target, dispatch_job_id) {
            continue;
        }
        // SAFETY: a plain signal to a process just verified to be the one that
        // carried this dispatch's id; an already gone pid answers ESRCH.
        unsafe {
            libc::kill(target.pid as libc::pid_t, signal);
        }
        sent.push(target);
    }
    sent
}

/// The targets still alive (with the same start time) after `timeout`.
#[cfg(unix)]
fn wait_until_gone<'a>(targets: &[&'a Target], timeout: std::time::Duration) -> Vec<&'a Target> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        let alive: Vec<&Target> = targets
            .iter()
            .copied()
            .filter(|target| {
                is_alive(target.pid)
                    && start_stamp(target.pid).as_deref() == Some(target.stamp.as_str())
            })
            .collect();
        if alive.is_empty() || std::time::Instant::now() >= deadline {
            return alive;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Stop everything a dispatch's run started (blocking). SIGTERM first, so a
/// server closes its listener cleanly, then SIGKILL for what ignored it; the
/// table is read again afterwards for what was started meanwhile.
#[cfg(unix)]
pub fn reap_dispatch(dispatch_job_id: &str) -> ReapReport {
    const TERM_GRACE: std::time::Duration = std::time::Duration::from_millis(1500);
    const KILL_GRACE: std::time::Duration = std::time::Duration::from_millis(1000);
    const ROUNDS: usize = 3;

    let mut report = ReapReport::default();
    if dispatch_job_id.trim().is_empty() {
        return report;
    }
    let own_pid = std::process::id();
    for _ in 0..ROUNDS {
        let Some(table) = process_table(dispatch_job_id) else {
            tracing::warn!(
                dispatch_job_id,
                "cannot read the process table to reap a dispatch"
            );
            report.note_unverifiable(1, 0);
            return report;
        };
        let targets = run_processes(&table.rows, own_pid);
        let (in_run, beside) = table.unverifiable(&targets, own_pid);
        if in_run + beside > 0 {
            tracing::warn!(
                dispatch_job_id,
                in_run,
                beside,
                "processes of this user cannot be inspected: the dispatch's run cannot be fully verified"
            );
        }
        report.note_unverifiable(in_run, beside);
        if targets.is_empty() {
            report.survivors.clear();
            return report;
        }
        let sent = signal_verified(&targets, dispatch_job_id, libc::SIGTERM);
        if sent.is_empty() {
            // Every one changed identity since the snapshot: nothing is ours.
            return report;
        }
        report.signalled += sent.len();
        let stubborn = wait_until_gone(&sent, TERM_GRACE);
        if stubborn.is_empty() {
            continue;
        }
        let owned: Vec<Target> = stubborn.into_iter().cloned().collect();
        let killed = signal_verified(&owned, dispatch_job_id, libc::SIGKILL);
        report.survivors = wait_until_gone(&killed, KILL_GRACE)
            .iter()
            .map(|target| target.pid)
            .collect();
    }
    report
}

#[cfg(not(unix))]
pub fn reap_dispatch(_dispatch_job_id: &str) -> ReapReport {
    ReapReport::default()
}

/// [`reap_dispatch`] off the async runtime's threads.
pub async fn reap_dispatch_async(dispatch_job_id: &str) -> ReapReport {
    let id = dispatch_job_id.to_string();
    // A reap that did not complete says nothing about what runs.
    let report = tokio::task::spawn_blocking(move || reap_dispatch(&id))
        .await
        .unwrap_or(ReapReport {
            unverified: true,
            ..Default::default()
        });
    if report.signalled > 0 {
        tracing::info!(
            dispatch_job_id,
            signalled = report.signalled,
            survivors = report.survivors.len(),
            "stopped the processes a worker left after its dispatch"
        );
    }
    if !report.survivors.is_empty() {
        tracing::warn!(
            dispatch_job_id,
            survivors = ?report.survivors,
            "processes of a finished dispatch survived SIGKILL"
        );
    }
    report
}

#[cfg(test)]
#[path = "dispatch_reaper_test.rs"]
mod dispatch_reaper_test;

#[cfg(test)]
mod running_command_tests {
    use super::*;

    #[test]
    fn a_command_is_what_started_after_the_last_sign_of_life() {
        // The agent and its MCP servers, then a last sign at 1 000.
        let launch = [100, 103, 130];
        assert_eq!(command_since(&launch, 1_000), RunCommand::Absent);
        assert_eq!(command_since(&[], 1_000), RunCommand::Absent);
        // A dev server a finished tool left behind.
        assert_eq!(command_since(&[100, 103, 900], 1_000), RunCommand::Absent);
        assert_eq!(
            command_since(&[100, 103, 1_001], 1_000),
            RunCommand::Running
        );
        // An agent hung at its start: its own processes are no command.
        assert_eq!(command_since(&launch, 90), RunCommand::Absent);
    }

    #[test]
    fn a_stamp_gives_its_start_time_on_every_unix() {
        assert_eq!(
            stamp_started_at("bsd:1766550000.123", None),
            Some(1_766_550_000)
        );
        assert_eq!(
            stamp_started_at("proc:boot-id:250", Some((1_000, 100))),
            Some(1_002)
        );
        assert_eq!(stamp_started_at("proc:250", None), None);
        assert_eq!(stamp_started_at("ps:Thu Dec 24", Some((1, 1))), None);
    }

    #[cfg(unix)] // start_stamp reads /proc, libproc or the ps program, which Windows lacks
    #[test]
    fn this_process_started_a_moment_ago() {
        let stamp = start_stamp(std::process::id()).unwrap();
        let started = stamp_started_at(&stamp, boot_clock()).unwrap();
        let age = chrono::Utc::now().timestamp() - started;
        assert!((-5..3_600).contains(&age), "{age}");
    }
}
