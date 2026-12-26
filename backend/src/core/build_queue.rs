//! KT-1772. One FIFO across Kronn processes and the checkout qualification
//! tool. Both sides of the protocol use byte zero for the lease, JSON at
//! offset one, and an admission lock while reading or updating the queue.
//! See scripts/ci/qualification/queue.py.
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

static CONFIGURED: AtomicUsize = AtomicUsize::new(0);
pub const LIMIT_ENV: &str = "KRONN_WORKER_MAX_CONCURRENT_BUILDS";

pub fn configure(limit: Option<u32>) {
    CONFIGURED.store(limit.unwrap_or_default() as usize, Ordering::Relaxed);
}

pub fn default_limit(cpus: usize) -> usize {
    (cpus / 4).clamp(1, 2)
}

pub fn limit() -> usize {
    let configured = CONFIGURED.load(Ordering::Relaxed);
    if configured != 0 {
        return configured;
    }
    crate::core::child_env::var(LIMIT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|n| *n > 0)
        .unwrap_or_else(|| {
            default_limit(std::thread::available_parallelism().map_or(1, usize::from))
        })
}

fn directory() -> io::Result<PathBuf> {
    #[cfg(any(test, feature = "test-support"))]
    if crate::core::test_mode::on() {
        static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        return Ok(DIR
            .get_or_init(|| tempfile::tempdir().expect("test build queue"))
            .path()
            .to_owned());
    }
    let home = directories::BaseDirs::new()
        .ok_or_else(|| io::Error::other("no home for the build queue"))?;
    Ok(home.home_dir().join(".cache/kronn/build-queue"))
}

#[cfg(not(windows))]
fn lock(file: &File) -> io::Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(std::fs::TryLockError::WouldBlock) => Ok(false),
        Err(std::fs::TryLockError::Error(error)) => Err(error),
    }
}

// Windows enforces locks on reads. Leave the JSON after byte zero readable
// for the other processes, matching Python's msvcrt.locking(..., 1).
#[cfg(windows)]
fn lock(file: &File) -> io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_LOCK_VIOLATION;
    use windows_sys::Win32::Storage::FileSystem::{
        LockFileEx, LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY,
    };
    // SAFETY: this synchronous file stays open, and the zeroed OVERLAPPED
    // provides the byte offset for the duration of this nonblocking call.
    let locked = unsafe {
        let mut offset = std::mem::zeroed();
        LockFileEx(
            file.as_raw_handle(),
            LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
            0,
            1,
            0,
            &mut offset,
        )
    };
    if locked != 0 {
        return Ok(true);
    }
    let error = io::Error::last_os_error();
    if error.raw_os_error() == Some(ERROR_LOCK_VIOLATION as i32) {
        Ok(false)
    } else {
        Err(error)
    }
}

fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

#[derive(Serialize, Deserialize)]
struct Row {
    pid: u32,
    branch: String,
    check: String,
    limit: usize,
    state: String,
    since: f64,
}

fn admission(dir: &Path) -> io::Result<Option<File>> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(dir.join("admission"))?;
    Ok(lock(&file)?.then_some(file))
}

fn active(dir: &Path) -> io::Result<Vec<(PathBuf, Row)>> {
    let mut rows = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_none_or(|ext| ext != "ticket") || !entry.file_type()?.is_file() {
            continue;
        }
        let mut file = OpenOptions::new().read(true).write(true).open(&path)?;
        if lock(&file)? {
            drop(file);
            std::fs::remove_file(path)?;
            continue;
        }
        file.seek(SeekFrom::Start(1))?;
        let row: Row = serde_json::from_reader(file.take(64 * 1024))?;
        rows.push((path, row));
    }
    rows.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    Ok(rows)
}

/// Waiting and running requests keep the file locked until dropped, including
/// when a command is cancelled or the future waiting for a slot is dropped.
pub struct Ticket {
    dir: PathBuf,
    row: Row,
    lease: Option<(PathBuf, File)>,
}

tokio::task_local! { static ADMITTED: String; }

/// A qualification run can itself be an integration validation. Its Python
/// scheduler can reuse this ticket after verifying the live lease.
pub fn qualification_ticket(binary: &str, args: &[String]) -> Option<String> {
    let wrapper = match binary.trim_end_matches(".exe") {
        "make" | "gmake" => args.iter().any(|arg| arg == "qualify"),
        "python3" | "python" => args
            .first()
            .is_some_and(|script| Path::new(script).ends_with("scripts/ci/qualify.py")),
        _ => false,
    };
    if wrapper {
        ADMITTED.try_with(Clone::clone).ok()
    } else {
        None
    }
}

/// Only commands Kronn launches directly. Avoid recording arguments (which
/// may contain secrets) and let the checkout qualification tool queue itself.
fn heavy(binary: &str, args: &[String]) -> bool {
    let name = Path::new(binary)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    let name = name.trim_end_matches(".exe").trim_end_matches(".cmd");
    let mut words = args.iter().map(String::as_str).take_while(|a| *a != "--");
    if words
        .clone()
        .any(|a| matches!(a, "--version" | "-V" | "--help" | "-h"))
    {
        return false;
    }
    match name {
        "cargo" => words.any(|a| {
            matches!(
                a,
                "b" | "build"
                    | "c"
                    | "check"
                    | "clippy"
                    | "nextest"
                    | "t"
                    | "test"
                    | "r"
                    | "run"
                    | "bench"
                    | "doc"
                    | "rustc"
                    | "install"
            )
        }),
        "go" | "dotnet" | "docker" | "podman" => {
            words.any(|a| matches!(a, "build" | "test" | "publish" | "run-tests"))
        }
        "npm" | "npx" | "pnpm" | "yarn" | "bun" | "bunx" => words.any(|a| {
            matches!(
                a,
                "ci" | "install"
                    | "build"
                    | "test"
                    | "lint"
                    | "tsc"
                    | "typecheck"
                    | "vite"
                    | "vitest"
                    | "jest"
                    | "webpack"
            ) || a.starts_with("build:")
                || a.starts_with("test:")
        }),
        "make" | "gmake" => !words.any(|a| a == "qualify" || a.starts_with("qualify-")),
        "cmake" => words.any(|a| a == "--build"),
        "rustc" | "cargo-nextest" | "cargo-clippy" | "ninja" | "mvn" | "mvnw" | "gradle"
        | "gradlew" | "tsc" | "vitest" | "jest" | "pytest" | "webpack" => true,
        _ => false,
    }
}

impl Ticket {
    /// An integration validation already owns a ticket across its sandbox
    /// preparation and command. Its inner Quick Exec must not take another.
    pub async fn run<F: std::future::Future>(self, command: F) -> F::Output {
        let name = self
            .lease
            .as_ref()
            .expect("admitted ticket")
            .0
            .file_name()
            .expect("ticket name")
            .to_string_lossy()
            .into_owned();
        let result = ADMITTED.scope(name, command).await;
        drop(self);
        result
    }

    pub async fn for_command(
        cwd: &Path,
        binary: &str,
        args: &[String],
    ) -> io::Result<Option<Self>> {
        if ADMITTED.try_with(|_| ()).is_ok() || !heavy(binary, args) {
            return Ok(None);
        }
        Self::new(cwd, "build command")?
            .wait(|_| async {})
            .await
            .map(Some)
    }

    pub fn new(cwd: &Path, check: &str) -> io::Result<Self> {
        Self::at(directory()?, cwd, check, limit())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn isolated(dir: &Path, check: &str) -> io::Result<Self> {
        Self::at(dir.into(), dir, check, 1)
    }

    fn at(dir: PathBuf, cwd: &Path, check: &str, limit: usize) -> io::Result<Self> {
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(true).create(&dir)?;
        let row = Row {
            pid: std::process::id(),
            branch: cwd
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            check: check.to_string(),
            limit: limit.max(1),
            state: "waiting".into(),
            since: now().as_secs_f64(),
        };
        Ok(Self {
            dir,
            row,
            lease: None,
        })
    }

    fn write(file: &mut File, row: &Row) -> io::Result<()> {
        file.seek(SeekFrom::Start(1))?;
        serde_json::to_writer(&mut *file, row)?;
        let end = file.stream_position()?;
        file.set_len(end)?;
        file.flush()
    }

    /// One nonblocking admission attempt. A full queue returns a public
    /// reason, never an unbudgeted fallback.
    pub fn poll(&mut self) -> io::Result<Option<String>> {
        if self.row.state == "running" {
            return Ok(None);
        }
        let Some(_guard) = admission(&self.dir)? else {
            return Ok(Some("host build queue: waiting for admission".into()));
        };
        if self.lease.is_none() {
            let path = self.dir.join(format!(
                "{:020}-{}.ticket",
                now().as_nanos(),
                uuid::Uuid::new_v4()
            ));
            let mut file = OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&path)?;
            if !lock(&file)? {
                return Err(io::Error::other("could not lock new build ticket"));
            }
            Self::write(&mut file, &self.row)?;
            self.lease = Some((path, file));
        }
        let rows = active(&self.dir)?;
        let (path, file) = self.lease.as_mut().expect("registered ticket");
        let cap = rows.iter().map(|(_, r)| r.limit).min().unwrap_or(1);
        let running = rows.iter().filter(|(_, r)| r.state == "running").count();
        let earlier = rows
            .iter()
            .filter(|(p, r)| p < path && r.state == "waiting")
            .count();
        if running >= cap || earlier != 0 {
            return Ok(Some(format!(
                "host build queue: {running}/{cap} slots in use, {earlier} waiting ahead"
            )));
        }
        self.row.state = "running".into();
        self.row.since = now().as_secs_f64();
        Self::write(file, &self.row)?;
        Ok(None)
    }

    pub async fn wait<F>(mut self, announce: impl FnOnce(String) -> F) -> io::Result<Self>
    where
        F: std::future::Future<Output = ()>,
    {
        let mut announce = Some(announce);
        loop {
            let (ticket, waited) = tokio::task::spawn_blocking(move || {
                let waited = self.poll();
                (self, waited)
            })
            .await?;
            self = ticket;
            let Some(reason) = waited? else {
                return Ok(self);
            };
            if let Some(announce) = announce.take() {
                tracing::info!(check = %self.row.check, %reason, "waiting for a build slot");
                announce(reason).await;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let Some((path, lease)) = self.lease.take() else {
            return;
        };
        // If admission is busy, the next scan reaps the unlocked row.
        if let Ok(Some(_guard)) = admission(&self.dir) {
            drop(lease);
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn host_build_budget_only_charges_direct_heavy_commands_once() {
        for (command, args, expected) in [
            ("cargo", "+stable nextest run", true),
            ("cargo.exe", "build --locked", true),
            ("cargo", "metadata", false),
            ("cargo", "test --help", false),
            ("git", "show build", false),
            ("make", "qualify", false),
            ("make", "test", true),
            ("pnpm.cmd", "run build", true),
            ("go", "test ./...", true),
            ("npm", "view react", false),
        ] {
            let args = args
                .split_whitespace()
                .map(str::to_owned)
                .collect::<Vec<_>>();
            assert_eq!(heavy(command, &args), expected, "{command} {args:?}");
        }
        let temp = tempfile::tempdir().unwrap();
        let mut validation = Ticket::isolated(temp.path(), "validation").unwrap();
        assert!(validation.poll().unwrap().is_none());
        let mut warm = Ticket::isolated(temp.path(), "warm-up").unwrap();
        let qualify = ["qualify".to_string()];
        assert!(qualification_ticket("make", &qualify).is_none());
        validation
            .run(async {
                assert!(warm.poll().unwrap().is_some());
                let name = qualification_ticket("make", &qualify).unwrap();
                assert!(temp.path().join(name).is_file());
                assert!(qualification_ticket("cargo", &qualify).is_none());
                assert!(Ticket::for_command(temp.path(), "cargo", &["check".into()])
                    .await
                    .unwrap()
                    .is_none());
            })
            .await;
        assert!(warm.poll().unwrap().is_none());
    }

    #[tokio::test]
    async fn host_build_budget_cancelled_wait_and_abandoned_ticket_are_reaped() {
        let tmp = tempfile::tempdir().unwrap();
        let mut first = Ticket::isolated(tmp.path(), "warm-up").unwrap();
        assert!(first.poll().unwrap().is_none());
        let second = Ticket::isolated(tmp.path(), "validation").unwrap();
        let (send, received) = tokio::sync::oneshot::channel();
        let waiting = tokio::spawn(second.wait(move |reason| async move {
            let _ = send.send(reason);
        }));
        assert!(received.await.unwrap().contains("1/1"));
        waiting.abort();
        let _ = waiting.await;
        drop(first);
        std::fs::write(tmp.path().join("0.ticket"), b"abandoned").unwrap();
        let mut last = Ticket::isolated(tmp.path(), "review").unwrap();
        assert!(last.poll().unwrap().is_none());
        assert_eq!(active(tmp.path()).unwrap().len(), 1);
    }
    #[test]
    fn host_build_budget_is_fifo_and_the_smallest_active_limit_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let ticket = |label, n| Ticket::at(tmp.path().into(), tmp.path(), label, n).unwrap();
        let mut first = ticket("first", 1);
        let mut second = ticket("second", 1);
        let mut last = ticket("last", 3);
        assert!(first.poll().unwrap().is_none());
        assert!(second.poll().unwrap().unwrap().contains("1/1"));
        assert!(last.poll().unwrap().unwrap().contains("1 waiting ahead"));
        drop(first);
        assert!(last.poll().unwrap().is_some());
        assert!(second.poll().unwrap().is_none());
        drop(second);
        assert!(last.poll().unwrap().is_none());
        drop(last);
        assert!(active(tmp.path()).unwrap().is_empty());
        assert_eq!([1, 4, 8, 24].map(default_limit), [1, 1, 2, 2]);
    }
}
