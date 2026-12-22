//! KT-932 — inactivity watchdog for a model stream.
//!
//! A local model can stay silent for a long time and still be alive: loading
//! tens of gigabytes of weights, then reading a long prompt, both happen before
//! the first token. What it cannot be is silent *for ever*: the machine slept,
//! Ollama's runner went away, a NAT dropped the flow — the TCP connection stays
//! open and mute, and neither end ever notices. A wall-clock budget for the whole
//! run cannot tell those two apart, so the signal here is *progress*: every byte,
//! ACP frame or token that arrives restarts the clock, and only a silence of the
//! full delay ends the run.
//!
//! Two shapes, one policy:
//! - the native HTTP stream reads bytes one at a time, so [`next_within`] bounds
//!   each read — no shared state needed;
//! - an ACP turn is one long `session/prompt` future fed by another task, so
//!   [`IdleWatchdog`] carries the progress across: the producer calls
//!   [`IdleWatchdog::beat`], the owner awaits [`IdleWatchdog::expired`].
//!
//! A silent model is not the only legitimate silence: an ACP agent running a
//! tool (a build, a test run) produces no frame while the tool is working, for
//! far longer than a model is ever allowed to stay quiet.
//! [`IdleWatchdog::begin_tool`]/[`IdleWatchdog::end_tool`] let the owner swap
//! in a much wider bound — [`tool_execution_timeout`] — for exactly the span a
//! tool call is open, so the model's own delay resumes the moment it closes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{Stream, StreamExt};
use tokio::time::Instant;

/// How long a model may stay silent before the run is declared dead.
///
/// It has to let the FIRST token of a large local model through, cold: weights
/// read from disk, then the whole prompt processed, with nothing on the wire
/// until both are done. Fifteen minutes is also the floor the streaming layer
/// already grants any agent that writes its answer at the end
/// (`NON_STREAMING_STALL_TIMEOUT`), so the two agree on what "silent but maybe
/// alive" means. Callers that carry an operator's setting pass that instead:
/// the discussion's "Agent inactivity timeout" and a workflow step's
/// `stall_timeout_secs` both become the delay of this watchdog.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(15 * 60);

/// How much wider the bound on one ACP tool call is than the model's own
/// inactivity delay, while that call is open. OpenCode (and any ACP agent)
/// emits no frame while a tool runs — a `cargo test` or a build routinely
/// takes 20-60 minutes — so judging it by the model's silence budget would cut
/// a healthy run. Scaling the SAME configured delay keeps one operator
/// setting in charge of both, and is already generous at its 15-minute floor
/// (2h) or a workflow step's 30-minute default (4h).
const TOOL_TIMEOUT_MULTIPLIER: u32 = 8;

/// The bound on one ACP tool call in flight, derived from the model's own
/// configured delay. See [`TOOL_TIMEOUT_MULTIPLIER`].
pub fn tool_execution_timeout(model_limit: Duration) -> Duration {
    model_limit.saturating_mul(TOOL_TIMEOUT_MULTIPLIER)
}

/// The progress a stall reason gives when nothing at all came back.
pub const NO_FIRST_TOKEN: &str = "without ever sending a first token";

/// Leads every explicit stall reason. It is the same wording the workflow step
/// watchdog has always used, so `is_stall_error` and a step's `on_timeout`
/// routing keep recognising a stalled run whichever watchdog fired first.
const STALL_PREFIX: &str = "Agent stalled (no output for";

fn micros(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

struct Shared {
    origin: Instant,
    /// Microseconds since `origin` of the latest progress.
    last_beat_us: AtomicU64,
    beats: AtomicU64,
    /// The limit currently in force: the model's own delay, or — while a tool
    /// call is open — the much wider [`tool_execution_timeout`].
    active_limit_us: AtomicU64,
    /// The tool calls still open, oldest first, by call id when the runtime
    /// gives one. Parallel calls each hold the tool bound until they end.
    open_tools: Mutex<Vec<(Option<String>, String)>>,
    /// Wakes [`IdleWatchdog::expired`] when the limit in force changes, so a
    /// narrower one applies at once instead of after the old deadline.
    limit_changed: tokio::sync::Notify,
}

/// Progress clock shared between whoever sees the model's output and whoever
/// owns the run. Cloning shares the clock.
#[derive(Clone)]
pub struct IdleWatchdog {
    shared: Arc<Shared>,
    /// The model's own delay — what `active_limit_us` reverts to once a tool
    /// call ends. Immutable: only the active limit moves.
    model_limit: Duration,
}

impl IdleWatchdog {
    /// Starts counting now: a model that never produces anything is as dead as
    /// one that stops halfway.
    pub fn new(limit: Duration) -> Self {
        Self {
            shared: Arc::new(Shared {
                origin: Instant::now(),
                last_beat_us: AtomicU64::new(0),
                beats: AtomicU64::new(0),
                active_limit_us: AtomicU64::new(micros(limit)),
                open_tools: Mutex::new(Vec::new()),
                limit_changed: tokio::sync::Notify::new(),
            }),
            model_limit: limit,
        }
    }

    /// The limit currently in force — the model's own delay, or the wider tool
    /// bound while [`IdleWatchdog::begin_tool`] has one open.
    pub fn limit(&self) -> Duration {
        Duration::from_micros(self.shared.active_limit_us.load(Ordering::Acquire))
    }

    /// Something arrived. Restarts the silence.
    pub fn beat(&self) {
        let elapsed = self.shared.origin.elapsed().as_micros();
        self.shared.last_beat_us.store(
            u64::try_from(elapsed).unwrap_or(u64::MAX),
            Ordering::Release,
        );
        self.shared.beats.fetch_add(1, Ordering::Relaxed);
    }

    /// A tool call started: the model's own silence budget is suspended, and
    /// `limit` — expected to be [`tool_execution_timeout`] of the model's own
    /// delay — takes over until every open call has ended. A call already
    /// open under the same `id` is a progress update, not a new call.
    pub fn begin_tool(&self, id: Option<&str>, name: &str, limit: Duration) {
        let mut open = self.shared.open_tools.lock().unwrap();
        let known = id.is_some_and(|id| {
            open.iter()
                .any(|(open_id, _)| open_id.as_deref() == Some(id))
        });
        if !known {
            open.push((id.map(str::to_owned), name.to_owned()));
        }
        self.set_limit(limit);
    }

    /// A tool call reached a terminal state (success, failure or
    /// cancellation). An id that is not open, or no id, closes the latest
    /// call announced without one: some runtimes number their ends only.
    /// The model's own delay is back once no call remains open.
    pub fn end_tool(&self, id: Option<&str>) {
        let mut open = self.shared.open_tools.lock().unwrap();
        let by_id = id.and_then(|id| {
            open.iter()
                .position(|(open_id, _)| open_id.as_deref() == Some(id))
        });
        let index = by_id
            .or_else(|| open.iter().rposition(|(open_id, _)| open_id.is_none()))
            .or_else(|| id.is_none().then(|| open.len().checked_sub(1)).flatten());
        if let Some(index) = index {
            open.remove(index);
        }
        if open.is_empty() {
            self.set_limit(self.model_limit);
        }
    }

    fn set_limit(&self, limit: Duration) {
        let previous = self
            .shared
            .active_limit_us
            .swap(micros(limit), Ordering::AcqRel);
        if previous != micros(limit) {
            self.shared.limit_changed.notify_waiters();
        }
    }

    /// The oldest tool call still open, if a silence is being measured against
    /// its bound rather than the model's own delay.
    pub fn active_tool(&self) -> Option<String> {
        self.shared
            .open_tools
            .lock()
            .unwrap()
            .first()
            .map(|(_, name)| name.clone())
    }

    /// How many times progress was reported — what a stall message says the
    /// model had done before it went quiet.
    pub fn beats(&self) -> u64 {
        self.shared.beats.load(Ordering::Relaxed)
    }

    /// Resolves once nothing has been reported for the limit presently in
    /// force. Never resolves while progress keeps coming.
    ///
    /// The deadline is recomputed from the latest beat (and the limit in
    /// force) after every sleep, so a beat — or a switch to the tool bound —
    /// just before the deadline buys a whole new delay rather than being
    /// rounded up to two.
    pub async fn expired(&self) {
        loop {
            // Registered before the state is read, so a change in between
            // still wakes this wait.
            let changed = self.shared.limit_changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable();
            let last = self.shared.last_beat_us.load(Ordering::Acquire);
            let limit = self.limit();
            let deadline = self.shared.origin + Duration::from_micros(last) + limit;
            tokio::select! {
                _ = tokio::time::sleep_until(deadline) => {
                    if self.shared.last_beat_us.load(Ordering::Acquire) == last
                        && self.limit() == limit
                    {
                        return;
                    }
                }
                _ = &mut changed => {}
            }
        }
    }
}

/// The stream stayed silent for the whole limit.
#[derive(Debug, PartialEq, Eq)]
pub struct Silent;

/// The next item of `stream`, or [`Silent`] once `limit` passes without one.
/// `None` for the limit waits as long as it takes: a response that is not
/// streamed arrives in one piece when the generation is over, so silence while
/// it runs says nothing about whether the model is alive.
pub async fn next_within<S>(
    stream: &mut S,
    limit: Option<Duration>,
) -> Result<Option<S::Item>, Silent>
where
    S: Stream + Unpin,
{
    match limit {
        Some(limit) => tokio::time::timeout(limit, stream.next())
            .await
            .map_err(|_| Silent),
        None => Ok(stream.next().await),
    }
}

/// `15 min`, `90 s` — whichever reads naturally for the delay.
fn spoken(limit: Duration) -> String {
    let secs = limit.as_secs();
    if secs >= 60 && secs.is_multiple_of(60) {
        format!("{} min", secs / 60)
    } else {
        format!("{secs} s")
    }
}

/// The failure a silent stream ends with. Says what stopped, for how long, how
/// far the model had got, and what Kronn did about it — the operator reading a
/// red step must not have to guess whether this was a crash or a decision.
///
/// `progress` completes "…before it went quiet": `"after 42 chunks"`, or
/// `"without ever sending a first token"`.
pub fn stall_reason(what: &str, limit: Duration, progress: &str) -> String {
    format!(
        "{STALL_PREFIX} {}s): {what} sent no data for {} {progress}. Kronn cancelled the \
         generation so the model is free for the next request. If this model is only slow to \
         start, raise the agent inactivity timeout (Settings › Agents and models, or the step's \
         `stall_timeout_secs`).",
        limit.as_secs(),
        spoken(limit),
    )
}

/// True when a step's last error came from the stall watchdog (no agent output
/// for `stall_timeout_secs`), as opposed to a crash/non-zero exit. Kept in sync
/// with the `bail!` in `workflows::steps::drive_agent_to_output`; pure + unit-tested.
pub fn is_stall_error(err_msg: &str) -> bool {
    err_msg.contains("Agent stalled")
}

/// Whether `text` is a failure produced by [`stall_reason`] or
/// [`tool_stall_reason`].
pub fn is_stall_reason(text: &str) -> bool {
    text.starts_with(STALL_PREFIX)
}

/// KT-2107 — the bound a [`stall_reason`] or [`tool_stall_reason`] states, so a
/// stop inside a long tool call is not reported with the model's own delay.
pub fn stall_limit(text: &str) -> Option<Duration> {
    let rest = text.trim_start().strip_prefix(STALL_PREFIX)?.trim_start();
    let secs = rest.split_once("s)")?.0.parse().ok()?;
    Some(Duration::from_secs(secs))
}

/// The failure when a tool call itself runs past [`tool_execution_timeout`].
/// Unlike [`stall_reason`] this is not an accusation of silence from the
/// model — the agent was busy running `tool` — so the wording says that
/// instead, and names the tool so the operator knows what to look at.
pub fn tool_stall_reason(agent: &str, tool: &str, limit: Duration) -> String {
    format!(
        "{STALL_PREFIX} {}s): {agent}'s \"{tool}\" tool call ran past its {} bound without \
         reaching a result. Kronn cancelled the generation so the model is free for the next \
         request. If \"{tool}\" legitimately takes longer, raise the agent inactivity timeout \
         (Settings › Agents and models, or the step's `stall_timeout_secs`): this bound scales from it.",
        limit.as_secs(),
        spoken(limit),
    )
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn silence_for_the_whole_limit_expires() {
        let watchdog = IdleWatchdog::new(Duration::from_secs(60));
        let started = Instant::now();
        watchdog.expired().await;
        assert_eq!(started.elapsed(), Duration::from_secs(60));
        assert_eq!(watchdog.beats(), 0, "nothing ever arrived");
    }

    #[tokio::test(start_paused = true)]
    async fn progress_restarts_the_clock_and_only_the_last_silence_counts() {
        let watchdog = IdleWatchdog::new(Duration::from_secs(60));
        let started = Instant::now();
        let producer = watchdog.clone();
        tokio::spawn(async move {
            // Slow but alive: one token every 50 s for five minutes. Wall-clock
            // alone would have cut this at the first minute.
            for _ in 0..6 {
                tokio::time::sleep(Duration::from_secs(50)).await;
                producer.beat();
            }
        });
        watchdog.expired().await;
        assert_eq!(
            started.elapsed(),
            Duration::from_secs(6 * 50 + 60),
            "300 s of life, then a full 60 s of silence"
        );
        assert_eq!(watchdog.beats(), 6);
    }

    #[tokio::test(start_paused = true)]
    async fn a_beat_just_before_the_deadline_buys_a_whole_new_delay() {
        let watchdog = IdleWatchdog::new(Duration::from_secs(60));
        let started = Instant::now();
        let producer = watchdog.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(59)).await;
            producer.beat();
        });
        watchdog.expired().await;
        assert_eq!(started.elapsed(), Duration::from_secs(59 + 60));
    }

    /// DoD 2 — the default lets a large model's cold first token through and
    /// still ends a run that has really stopped.
    #[tokio::test(start_paused = true)]
    async fn the_default_lets_a_cold_first_token_through_and_ends_a_dead_stream() {
        let watchdog = IdleWatchdog::new(DEFAULT_IDLE_TIMEOUT);
        let started = Instant::now();
        let producer = watchdog.clone();
        tokio::spawn(async move {
            // Weights loading and the prompt being read: 14 minutes of nothing,
            // then the first token, then one every 5 minutes for an hour.
            tokio::time::sleep(Duration::from_secs(14 * 60)).await;
            for _ in 0..13 {
                producer.beat();
                tokio::time::sleep(Duration::from_secs(5 * 60)).await;
            }
        });
        watchdog.expired().await;
        // Last beat at 14 min + 12 × 5 min = 74 min, then silence for the limit.
        assert_eq!(
            started.elapsed(),
            Duration::from_secs((14 + 12 * 5) * 60) + DEFAULT_IDLE_TIMEOUT,
            "an hour of slow generation was never cut; the silence after it was"
        );
        assert!(DEFAULT_IDLE_TIMEOUT >= Duration::from_secs(10 * 60));
    }

    #[tokio::test(start_paused = true)]
    async fn next_within_gives_up_on_a_silent_stream_and_waits_when_unbounded() {
        let mut silent = futures::stream::pending::<u8>();
        assert_eq!(
            next_within(&mut silent, Some(Duration::from_secs(30))).await,
            Err(Silent)
        );

        let mut slow = Box::pin(async_stream::stream! {
            tokio::time::sleep(Duration::from_secs(3_600)).await;
            yield 7u8;
        });
        assert_eq!(
            next_within(&mut slow, None).await,
            Ok(Some(7)),
            "a response that is not streamed is allowed its hour"
        );

        let mut finished = futures::stream::empty::<u8>();
        assert_eq!(
            next_within(&mut finished, Some(Duration::from_secs(30))).await,
            Ok(None)
        );
    }

    #[test]
    fn the_reason_names_the_delay_and_is_recognised_as_a_stall() {
        let reason = stall_reason(
            "Ollama",
            Duration::from_secs(900),
            "without ever sending a first token",
        );
        assert!(is_stall_reason(&reason), "{reason}");
        assert!(reason.contains("no output for 900s"), "{reason}");
        assert!(
            reason.contains("Ollama sent no data for 15 min"),
            "{reason}"
        );
        assert!(
            reason.contains("without ever sending a first token"),
            "{reason}"
        );
        assert!(reason.contains("inactivity timeout"), "{reason}");

        let short = stall_reason("OpenCode", Duration::from_secs(90), "after 3 events");
        assert!(
            short.contains("sent no data for 90 s after 3 events"),
            "{short}"
        );
        assert!(!is_stall_reason("Agent exited with exit code 1"));
    }

    #[test]
    fn tool_execution_timeout_scales_the_model_delay() {
        assert_eq!(
            tool_execution_timeout(DEFAULT_IDLE_TIMEOUT),
            Duration::from_secs(2 * 60 * 60),
            "a 15-minute floor buys a 2-hour tool bound"
        );
        assert_eq!(
            tool_execution_timeout(Duration::from_secs(30 * 60)),
            Duration::from_secs(4 * 60 * 60)
        );
    }

    #[test]
    fn tool_stall_reason_names_the_tool_and_is_recognised_as_a_stall() {
        let reason = tool_stall_reason("OpenCode", "cargo test", Duration::from_secs(7200));
        assert!(is_stall_reason(&reason), "{reason}");
        assert!(reason.contains("no output for 7200s"), "{reason}");
        assert!(
            reason.contains(r#"OpenCode's "cargo test" tool call"#),
            "{reason}"
        );
        assert!(reason.contains("120 min"), "{reason}");
    }

    /// A tool call in progress is not bound by the model's own delay: it only
    /// expires once ITS OWN (wider) bound passes with no further beat.
    #[tokio::test(start_paused = true)]
    async fn a_tool_call_in_progress_is_bound_by_its_own_wider_limit() {
        let watchdog = IdleWatchdog::new(Duration::from_secs(60));
        let tool_limit = tool_execution_timeout(Duration::from_secs(60));
        watchdog.begin_tool(None, "cargo test", tool_limit);
        let started = Instant::now();

        watchdog.expired().await;

        assert_eq!(
            started.elapsed(),
            tool_limit,
            "the model's 60s delay never applied"
        );
        assert_eq!(
            watchdog.active_tool(),
            Some("cargo test".to_owned()),
            "still naming it: expiry itself does not end the tool, the caller reads this to \
             build the reason"
        );
    }

    /// Progress on the tool itself (another beat while it is still open) buys
    /// the tool its own fresh window, exactly like a model's own progress.
    #[tokio::test(start_paused = true)]
    async fn progress_on_an_open_tool_call_restarts_its_own_window() {
        let watchdog = IdleWatchdog::new(Duration::from_secs(60));
        let tool_limit = Duration::from_secs(600);
        watchdog.begin_tool(None, "cargo test", tool_limit);
        let started = Instant::now();
        let producer = watchdog.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(500)).await;
            producer.beat();
        });

        watchdog.expired().await;

        assert_eq!(started.elapsed(), Duration::from_secs(500) + tool_limit);
    }

    /// Once the tool ends, the model's own (narrower) delay is back in force
    /// immediately — a silence that would never have worried the tool bound
    /// ends the run right on the model's schedule.
    #[tokio::test(start_paused = true)]
    async fn ending_a_tool_call_restores_the_models_own_limit() {
        let watchdog = IdleWatchdog::new(Duration::from_secs(60));
        watchdog.begin_tool(None, "cargo test", Duration::from_secs(3_600));
        watchdog.end_tool(None);
        assert_eq!(watchdog.active_tool(), None);
        assert_eq!(watchdog.limit(), Duration::from_secs(60));

        let started = Instant::now();
        watchdog.expired().await;
        assert_eq!(started.elapsed(), Duration::from_secs(60));
    }

    /// Two tool calls run side by side: the first one ending leaves the
    /// second on the tool bound; only the last end hands the clock back.
    #[tokio::test(start_paused = true)]
    async fn overlapping_tool_calls_keep_the_tool_bound_until_the_last_ends() {
        let watchdog = IdleWatchdog::new(Duration::from_secs(60));
        let tool_limit = Duration::from_secs(600);
        watchdog.begin_tool(Some("a"), "build", tool_limit);
        watchdog.begin_tool(Some("b"), "tests", tool_limit);
        watchdog.begin_tool(Some("a"), "build", tool_limit);
        watchdog.end_tool(Some("a"));
        assert_eq!(watchdog.limit(), tool_limit, "\"tests\" is still running");
        assert_eq!(watchdog.active_tool(), Some("tests".to_owned()));
        watchdog.end_tool(Some("b"));
        assert_eq!(watchdog.limit(), Duration::from_secs(60));
        assert_eq!(watchdog.active_tool(), None);

        // Calls a runtime numbers only by their ends balance the same way.
        watchdog.begin_tool(None, "one", tool_limit);
        watchdog.begin_tool(None, "two", tool_limit);
        watchdog.end_tool(Some("unknown-id"));
        assert_eq!(watchdog.limit(), tool_limit);
        watchdog.end_tool(None);
        assert_eq!(watchdog.limit(), Duration::from_secs(60));
    }

    /// A tool ending mid-wait applies the model's delay at once: the wait does
    /// not sleep on until the tool's own, much later deadline.
    #[tokio::test(start_paused = true)]
    async fn a_tool_ending_mid_wait_wakes_the_watchdog_onto_the_model_delay() {
        let watchdog = IdleWatchdog::new(Duration::from_secs(60));
        watchdog.begin_tool(Some("a"), "build", Duration::from_secs(3_600));
        let started = Instant::now();
        let producer = watchdog.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(10)).await;
            producer.end_tool(Some("a"));
        });

        watchdog.expired().await;

        assert_eq!(
            started.elapsed(),
            Duration::from_secs(60),
            "the model delay from the last beat, not the tool's hour"
        );
    }
}
