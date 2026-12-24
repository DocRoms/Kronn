//! KT-2236 — the host slept: time nobody could work in is not worker silence.
//!
//! The watchdog compares the wall clock with the time it was awake for. After a
//! sleep it moves the silent-worker clocks by the time slept, and for a while a
//! worker that died in the sleep is started again once. Each room is told once
//! per wake.

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

/// A shorter gap is a loaded host, which every activity delay absorbs.
pub const MIN_SLEEP: Duration = Duration::from_secs(60);

/// After a wake, how long a worker's failure is put down to the sleep.
pub const WAKE_WINDOW: Duration = Duration::from_secs(3 * 60);

/// How long the host slept while `wall` went by on the clock and the process
/// was awake for `awake`.
pub fn slept(wall: chrono::Duration, awake: Duration) -> Option<Duration> {
    let gap = wall.to_std().ok()?.checked_sub(awake)?;
    (gap >= MIN_SLEEP).then_some(gap)
}

#[derive(Debug)]
struct Wake {
    at: tokio::time::Instant,
    slept: Duration,
    /// Dispatches of the workers at work when the host fell asleep.
    working: HashSet<String>,
    revived: Vec<String>,
}

/// Wakes remembered to take their sleep out of a silence.
const SLEEPS_KEPT: usize = 32;

/// The last wake, while its window is open, and the recent sleeps.
#[derive(Debug, Default)]
pub struct WakeMemory {
    wake: Mutex<Option<Wake>>,
    /// When each ended, and how long it lasted.
    sleeps: Mutex<Vec<(chrono::DateTime<chrono::Utc>, Duration)>>,
}

impl WakeMemory {
    fn wake(&self) -> std::sync::MutexGuard<'_, Option<Wake>> {
        self.wake
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// How long the host slept since `at`.
    pub fn slept_since(&self, at: chrono::DateTime<chrono::Utc>) -> Duration {
        self.sleeps
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|(woke, _)| *woke > at)
            .map(|(_, slept)| *slept)
            .sum()
    }

    /// A second sleep in the window adds to the first: one notice for both.
    pub fn open(&self, slept: Duration, working: impl IntoIterator<Item = String>) {
        {
            let mut sleeps = self
                .sleeps
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if sleeps.len() == SLEEPS_KEPT {
                sleeps.remove(0);
            }
            sleeps.push((chrono::Utc::now(), slept));
        }
        let mut wake = self.wake();
        let (earlier, revived) = wake
            .take()
            .map(|wake| (wake.slept, wake.revived))
            .unwrap_or_default();
        *wake = Some(Wake {
            at: tokio::time::Instant::now(),
            slept: slept + earlier,
            working: working
                .into_iter()
                .filter(|dispatch| !revived.contains(dispatch))
                .collect(),
            revived,
        });
    }

    /// Whether `dispatch` was at work when the host fell asleep and has not been
    /// started again since: its failure in the window is worth one new start.
    pub fn may_revive(&self, dispatch: &str) -> bool {
        self.wake()
            .as_ref()
            .is_some_and(|wake| wake.at.elapsed() < WAKE_WINDOW && wake.working.contains(dispatch))
    }

    pub fn note_revived(&self, dispatch: &str) {
        if let Some(wake) = self.wake().as_mut() {
            if wake.working.remove(dispatch) {
                wake.revived.push(dispatch.to_string());
            }
        }
    }

    /// Once the window has passed: the time slept and the dispatches started again.
    pub fn close(&self) -> Option<(Duration, Vec<String>)> {
        let mut wake = self.wake();
        if wake.as_ref()?.at.elapsed() < WAKE_WINDOW {
            return None;
        }
        wake.take().map(|wake| (wake.slept, wake.revived))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_time_the_process_was_not_awake_for_is_sleep() {
        let secs = Duration::from_secs;
        assert_eq!(slept(chrono::Duration::seconds(15), secs(15)), None);
        assert_eq!(slept(chrono::Duration::seconds(70), secs(15)), None);
        assert_eq!(
            slept(chrono::Duration::seconds(12_600), secs(15)),
            Some(secs(12_585))
        );
        // A clock set back is no sleep.
        assert_eq!(slept(chrono::Duration::seconds(-3_600), secs(15)), None);
    }

    #[tokio::test(start_paused = true)]
    async fn a_worker_is_revived_once_and_told_once_the_window_passed() {
        let memory = WakeMemory::default();
        assert!(!memory.may_revive("a"));
        memory.open(MIN_SLEEP, ["a".to_string(), "b".to_string()]);
        assert!(memory.may_revive("a"));
        assert!(!memory.may_revive("started-after"));
        memory.note_revived("a");
        assert!(!memory.may_revive("a"));
        assert!(memory.close().is_none());
        // A second sleep does not give the same worker a second start.
        memory.open(MIN_SLEEP, ["a".to_string(), "b".to_string()]);
        assert!(!memory.may_revive("a"));
        assert!(memory.may_revive("b"));
        tokio::time::advance(WAKE_WINDOW).await;
        assert!(!memory.may_revive("b"));
        assert_eq!(memory.close(), Some((MIN_SLEEP * 2, vec!["a".to_string()])));
        assert!(memory.close().is_none());
        let hour = chrono::Duration::hours(1);
        assert_eq!(memory.slept_since(chrono::Utc::now() - hour), MIN_SLEEP * 2);
        assert_eq!(
            memory.slept_since(chrono::Utc::now() + hour),
            Duration::ZERO
        );
    }
}
