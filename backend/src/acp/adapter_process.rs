//! Process ownership shared by the two CLI-backed ACP adapters.
use std::{
    collections::VecDeque,
    process::ExitStatus,
    sync::{Arc, Mutex},
    time::Duration,
};

use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use super::AcpError;

/// Children come exclusively from the runner's group-owning launcher. Keeping
/// the group guard with the Child covers dropped prompt/shutdown futures too.
/// On Unix the group id is kept from spawn: once the leader is reaped `Child::id` is
/// gone, and descendants (stdio MCP servers, background commands) must still go.
struct OwnedChild {
    // Only Drop takes it, to hand an abandoned Windows turn to the runtime.
    child: Option<Child>,
    #[cfg(unix)]
    group: Option<i32>,
}

impl OwnedChild {
    fn new(child: Child) -> Self {
        #[cfg(unix)]
        let group = child
            .id()
            .and_then(|pid| i32::try_from(pid).ok())
            .filter(|pid| *pid > 1);
        Self {
            child: Some(child),
            #[cfg(unix)]
            group,
        }
    }

    fn child(&mut self) -> &mut Child {
        self.child.as_mut().expect("only Drop takes the child")
    }

    #[cfg(not(windows))]
    fn signal_group(&self) -> std::io::Result<()> {
        #[cfg(unix)]
        if let Some(pgid) = self.group {
            if unsafe { libc::kill(-pgid, libc::SIGKILL) } != 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() != Some(libc::ESRCH) {
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    async fn stop(&mut self) -> Result<(), AcpError> {
        let signal = self.signal_group();
        let kill = self.child().start_kill();
        let wait = self.child().wait().await;
        let errors: Vec<_> = [signal.err(), kill.err(), wait.err()]
            .into_iter()
            .flatten()
            .map(|error| error.to_string())
            .collect();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(AcpError::Transport(format!(
                "stop adapter process: {}",
                errors.join("; ")
            )))
        }
    }

    #[cfg(windows)]
    async fn stop(&mut self) -> Result<(), AcpError> {
        crate::core::cmd::stop_windows_tree(self.child())
            .await
            .map(|_| ())
            .map_err(|error| AcpError::Transport(format!("stop adapter process: {error}")))
    }
}

impl Drop for OwnedChild {
    fn drop(&mut self) {
        #[cfg(not(windows))]
        let _ = self.signal_group();
        #[cfg(windows)]
        if let (Some(mut child), Ok(runtime)) =
            (self.child.take(), tokio::runtime::Handle::try_current())
        {
            if child.id().is_some() {
                runtime.spawn(async move {
                    let _ = crate::core::cmd::stop_windows_tree(&mut child).await;
                });
            }
        }
        // The launcher also enables Child::kill_on_drop for portable cleanup.
    }
}

/// Bytes of adapter stderr kept for diagnostics. The pipe is drained in full
/// so a verbose child never blocks on it; only the end explains a failure.
const STDERR_TAIL_BYTES: usize = 8 * 1024;
/// Chars of that tail carried in the surfaced error, which callers cap too.
const STDERR_ERROR_EXCERPT_CHARS: usize = 600;
/// Descendants (MCP servers) can inherit the pipe and keep it open after the
/// adapter exits, so EOF is awaited briefly rather than indefinitely.
const STDERR_EOF_GRACE: Duration = Duration::from_millis(500);
/// Bound for reaping a child whose stdin broke: it has normally exited already.
const DEAD_CHILD_GRACE: Duration = Duration::from_secs(5);

/// Concurrently drained, bounded tail of an adapter's stderr. Kept out of the
/// ACP event stream: it reaches only logs and failure messages.
pub(super) struct StderrTail {
    /// The bytes kept, and whether earlier ones were dropped.
    buffer: Arc<Mutex<(VecDeque<u8>, bool)>>,
    reader: Option<JoinHandle<()>>,
}

impl StderrTail {
    pub(super) fn capture(stderr: Option<ChildStderr>) -> Self {
        let buffer = Arc::new(Mutex::new((VecDeque::new(), false)));
        let reader = stderr.map(|mut stderr| {
            let buffer = buffer.clone();
            tokio::spawn(async move {
                let mut chunk = [0u8; 4096];
                while let Ok(read) = stderr.read(&mut chunk).await {
                    if read == 0 {
                        break;
                    }
                    let mut kept = buffer.lock().unwrap();
                    let (tail, cut) = &mut *kept;
                    tail.extend(&chunk[..read]);
                    let excess = tail.len().saturating_sub(STDERR_TAIL_BYTES);
                    tail.drain(..excess);
                    *cut |= excess > 0;
                }
            })
        });
        Self { buffer, reader }
    }

    /// Redacted tail text, after the child's exit has been observed.
    pub(super) async fn finish(mut self) -> String {
        if let Some(mut reader) = self.reader.take() {
            if tokio::time::timeout(STDERR_EOF_GRACE, &mut reader)
                .await
                .is_err()
            {
                reader.abort();
            }
        }
        let bytes: Vec<u8> = {
            let kept = self.buffer.lock().unwrap();
            // A cut line may have lost the name that tells its value is
            // secret: it is dropped, since the masks could not see it.
            let skip = match kept.1 {
                true => kept.0.iter().position(|byte| *byte == b'\n'),
                false => Some(0),
            };
            let skip = skip.unwrap_or(kept.0.len());
            kept.0.iter().skip(skip).copied().collect()
        };
        let text = String::from_utf8_lossy(&bytes);
        crate::core::redact::redact_for_audit_artifact(text.trim()).0
    }

    /// Log the tail and attach its end to `cause`, the error the turn reports.
    pub(super) async fn into_error(self, program: &str, cause: String) -> AcpError {
        let tail = self.finish().await;
        if tail.is_empty() {
            tracing::warn!(program, "ACP adapter failed without stderr: {cause}");
            return AcpError::Transport(cause);
        }
        tracing::warn!(program, "ACP adapter failed: {cause}; stderr tail:\n{tail}");
        AcpError::Transport(format!("{cause}; stderr: {}", stderr_excerpt(&tail)))
    }

    /// The end of the tail, for a failure whose own report gave no reason.
    pub(super) async fn reason(self, program: &str) -> Option<String> {
        let tail = self.finish().await;
        if tail.is_empty() {
            return None;
        }
        tracing::warn!(program, "ACP adapter failed; stderr tail:\n{tail}");
        Some(stderr_excerpt(&tail))
    }

    /// Successful turns keep their stderr at debug level only.
    pub(super) async fn discard(self, program: &str) {
        let tail = self.finish().await;
        if !tail.is_empty() {
            tracing::debug!(program, "ACP adapter stderr tail:\n{tail}");
        }
    }
}

fn stderr_excerpt(tail: &str) -> String {
    let skip = tail
        .chars()
        .count()
        .saturating_sub(STDERR_ERROR_EXCERPT_CHARS);
    let marker = if skip > 0 { "…" } else { "" };
    format!("{marker}{}", tail.chars().skip(skip).collect::<String>())
}

impl Drop for StderrTail {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.take() {
            reader.abort();
        }
    }
}

#[derive(Default)]
struct State {
    child: Option<OwnedChild>,
    cancel: CancellationToken,
    active: bool,
}

#[derive(Default)]
pub(super) struct AdapterProcess(Mutex<State>);

/// The prompt owns this guard across every await, including stdin writes and
/// event delivery. Dropping a prompt cannot leave its child in a longer-lived
/// adapter. A rejected overlapping turn never owns or clears the active one.
pub(super) struct AdapterTurn<'a> {
    process: &'a AdapterProcess,
    cancel: CancellationToken,
    owns_turn: bool,
}

impl AdapterTurn<'_> {
    // A descendant can keep the output pipe open after the agent stops.
    // On cancellation leave the read loop and let wait report the cancellation.
    pub(super) async fn next_line<R: tokio::io::AsyncBufRead + Unpin>(
        &self,
        lines: &mut crate::agents::runner::LossyLines<R>,
    ) -> std::io::Result<Option<String>> {
        tokio::select! {
            biased;
            _ = self.cancelled() => Ok(None),
            line = lines.next_line() => line,
        }
    }

    pub(super) fn check_active(&self) -> Result<(), AcpError> {
        if self.owns_turn {
            Ok(())
        } else {
            Err(AcpError::Transport(
                "adapter already has an active prompt".into(),
            ))
        }
    }
}

impl std::ops::Deref for AdapterTurn<'_> {
    type Target = CancellationToken;

    fn deref(&self) -> &Self::Target {
        &self.cancel
    }
}

impl Drop for AdapterTurn<'_> {
    fn drop(&mut self) {
        if self.owns_turn {
            self.cancel.cancel();
            let child = {
                let mut state = self.process.0.lock().unwrap();
                state.active = false;
                state.child.take()
            };
            drop(child);
        }
    }
}

impl AdapterProcess {
    pub(super) fn begin_turn(&self) -> AdapterTurn<'_> {
        let mut state = self.0.lock().unwrap();
        if state.active {
            let cancel = CancellationToken::new();
            cancel.cancel();
            return AdapterTurn {
                process: self,
                cancel,
                owns_turn: false,
            };
        }
        state.active = true;
        state.cancel = CancellationToken::new();
        AdapterTurn {
            process: self,
            cancel: state.cancel.clone(),
            owns_turn: true,
        }
    }

    /// A cancel that arrives while resolving/spawning the executable remains
    /// authoritative when the child is finally registered, before any write.
    pub(super) async fn install(
        &self,
        child: Child,
        cancel: &CancellationToken,
    ) -> Result<(), AcpError> {
        let mut child = OwnedChild::new(child);
        {
            let mut state = self.0.lock().unwrap();
            if !cancel.is_cancelled() {
                state.child = Some(child);
                return Ok(());
            }
        }
        child.stop().await?;
        Err(AcpError::Transport(
            "adapter turn was cancelled during startup".into(),
        ))
    }

    pub(super) async fn wait(&self, cancel: &CancellationToken) -> Result<ExitStatus, AcpError> {
        // Never hold the state lock while waiting: a process can close stdout
        // before exiting, and cancel must still be able to signal its token.
        let child = self.0.lock().unwrap().child.take();
        let mut child =
            child.ok_or_else(|| AcpError::Transport("adapter turn was cancelled".into()))?;
        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                child.stop().await?;
                Err(AcpError::Transport("adapter turn was cancelled".into()))
            }
            status = child.child().wait() => status.map_err(|error| AcpError::Transport(format!("wait for adapter: {error}"))),
        }
    }

    /// A prompt write that fails usually means the child already died: its
    /// exit status and stderr are the cause, the broken pipe only the symptom.
    pub(super) async fn prompt_write_failure(
        &self,
        program: &str,
        operation: &str,
        error: std::io::Error,
        cancel: &CancellationToken,
        stderr: StderrTail,
    ) -> AcpError {
        let cause = match tokio::time::timeout(DEAD_CHILD_GRACE, self.wait(cancel)).await {
            Ok(Ok(status)) => {
                format!("{program} exited with status {status} before reading its prompt ({operation}: {error})")
            }
            Ok(Err(wait_error)) => format!("{operation}: {error}; {wait_error}"),
            Err(_) => format!("{operation}: {error}"),
        };
        stderr.into_error(program, cause).await
    }

    pub(super) async fn cancel(&self) -> Result<(), AcpError> {
        let child = {
            let mut state = self.0.lock().unwrap();
            state.cancel.cancel();
            state.child.take()
        };
        if let Some(mut child) = child {
            child.stop().await?;
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[cfg(unix)]
    fn fixture(dir: &std::path::Path) -> Child {
        shell_fixture(dir, "exec sleep 30")
    }

    #[cfg(unix)]
    fn shell_fixture(dir: &std::path::Path, script: &str) -> Child {
        crate::agents::runner::try_spawn(
            "sh",
            None,
            &["-c".into(), script.into()],
            dir,
            "",
            None,
            crate::agents::runner::SpawnIo::Adapter(&[]),
            None,
            None,
            None,
            None,
            None,
            &[],
            None,
            crate::core::background_priority::Priority::Normal,
            false,
        )
        .unwrap()
    }

    #[tokio::test]
    #[cfg(unix)] // a POSIX shell lets a descendant inherit the output pipe
    async fn cancellation_interrupts_a_read_while_a_descendant_holds_stdout() {
        let dir = tempfile::tempdir().unwrap();
        // Keep this group outside the adapter so its writer survives cancel.
        // The guard stops the group even if the assertion fails.
        let mut writer = OwnedChild::new(shell_fixture(
            dir.path(),
            "sleep 30 & echo ready; exec 1>&-; wait",
        ));
        let mut lines = crate::agents::runner::lossy_lines(writer.child().stdout.take().unwrap());
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("ready"));
        let process = AdapterProcess::default();
        let turn = process.begin_turn();
        {
            let reading = turn.next_line(&mut lines);
            tokio::pin!(reading);
            assert!(futures::poll!(&mut reading).is_pending());
            process.cancel().await.unwrap();
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), reading)
                    .await
                    .unwrap()
                    .unwrap(),
                None
            );
        }
        assert!(futures::poll!(Box::pin(lines.next_line())).is_pending());
        writer.stop().await.unwrap();
    }

    #[tokio::test]
    #[cfg(unix)] // runs a POSIX shell script fixture; relies on POSIX process groups and signals
    async fn dropping_a_turn_releases_its_registered_process() {
        let dir = tempfile::tempdir().unwrap();
        let process = AdapterProcess::default();
        let turn = process.begin_turn();
        process.install(fixture(dir.path()), &turn).await.unwrap();

        drop(turn);

        assert!(
            process.0.lock().unwrap().child.is_none(),
            "an abandoned prompt must not retain its running child in the adapter"
        );
    }

    /// A turn that exits normally still takes its group with it: a stdio MCP
    /// server or background command must not outlive the per-turn process.
    #[tokio::test]
    #[cfg(unix)] // runs a POSIX shell script fixture; relies on POSIX process groups and signals
    async fn a_normal_exit_clears_the_turn_s_process_group() {
        let dir = tempfile::tempdir().unwrap();
        let child = crate::agents::runner::try_spawn(
            "sh",
            None,
            &["-c".into(), "sleep 300 >/dev/null 2>&1 & exit 0".into()],
            dir.path(),
            "",
            None,
            crate::agents::runner::SpawnIo::Adapter(&[]),
            None,
            None,
            None,
            None,
            None,
            &[],
            None,
            crate::core::background_priority::Priority::Normal,
            false,
        )
        .unwrap();
        let pgid = child.id().unwrap() as i32;
        let process = AdapterProcess::default();
        let turn = process.begin_turn();
        process.install(child, &turn).await.unwrap();
        let status = process.wait(&turn).await.unwrap();
        assert!(status.success());
        drop(turn);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        let group_alive = || unsafe { libc::kill(-pgid, 0) == 0 };
        while group_alive() && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(
            !group_alive(),
            "group {pgid} must be empty after a normal exit"
        );
    }

    #[tokio::test]
    async fn overlapping_turn_is_rejected_without_replacing_the_active_cancellation() {
        let process = AdapterProcess::default();
        let active = process.begin_turn();
        let overlap = process.begin_turn();

        assert!(overlap.is_cancelled(), "one adapter cannot own two prompts");
        assert!(overlap.check_active().is_err());
        assert!(active.check_active().is_ok());
        drop(overlap);
        process.cancel().await.unwrap();
        assert!(
            active.is_cancelled(),
            "cancel must still reach the active turn"
        );
    }

    #[test]
    fn finishing_a_turn_permits_the_next_sequential_turn() {
        let process = AdapterProcess::default();
        let first = process.begin_turn();
        drop(first);
        let next = process.begin_turn();
        assert!(!next.is_cancelled());
    }

    #[tokio::test]
    #[cfg(unix)] // runs a POSIX shell script fixture
    async fn cancellation_before_registration_rejects_and_reaps_the_child() {
        let dir = tempfile::tempdir().unwrap();
        let process = AdapterProcess::default();
        let token = process.begin_turn();
        process.cancel().await.unwrap();
        let result = process.install(fixture(dir.path()), &token).await;
        assert!(
            matches!(result, Err(AcpError::Transport(error)) if error.contains("cancelled during startup"))
        );
        assert!(process.0.lock().unwrap().child.is_none());
        process.cancel().await.unwrap();
    }

    #[tokio::test]
    #[cfg(unix)] // runs a POSIX shell script fixture
    async fn cancellation_interrupts_a_wait_that_already_owns_the_child() {
        let dir = tempfile::tempdir().unwrap();
        let process = AdapterProcess::default();
        let token = process.begin_turn();
        process.install(fixture(dir.path()), &token).await.unwrap();
        let waiting = process.wait(&token);
        tokio::pin!(waiting);
        // Poll once so wait owns the child before cancel runs. No clock race.
        assert!(futures::poll!(&mut waiting).is_pending());
        process.cancel().await.unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), waiting)
            .await
            .unwrap();
        assert!(matches!(result, Err(AcpError::Transport(error)) if error.contains("cancelled")));
        process.cancel().await.unwrap();
    }

    #[cfg(unix)] // the fake agent is a POSIX shell script
    async fn tail_of(script: &str) -> String {
        let mut child =
            crate::core::cmd::async_cmd("sh", crate::core::process_env::ChildRoute::QuickExec)
                .args(["-c", script])
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
        let tail = StderrTail::capture(child.stderr.take());
        child.wait().await.unwrap();
        tail.finish().await
    }

    /// A value whose name was cut away with the start of its line would pass the
    /// masks: that line goes, the whole ones after it stay.
    #[cfg(unix)] // same POSIX shell script
    #[tokio::test]
    async fn a_line_cut_by_the_tail_never_shows_its_value() {
        // 8192 bytes from the end falls inside the value of the first line.
        let line = "printf 'APP_SECRET=%s\\n' $(printf 'correcthorse%.0s' $(seq 1 20)) >&2;";
        let filler = "printf 'x%.0s' $(seq 1 8100) >&2;";
        let whole = tail_of(&format!("{line} {filler} printf '\\nlast words' >&2")).await;
        assert!(!whole.contains("horse"), "{whole}");
        assert!(whole.ends_with("last words"), "{whole}");
        // One endless line: nothing in it can be told from a value.
        let endless = tail_of(&format!("printf 'APP_SECRET=' >&2; {filler} {filler}")).await;
        assert_eq!(endless, "");
        let short = tail_of("printf 'only words' >&2").await;
        assert_eq!(short, "only words");
    }
}
