//! One workflow step drives the owner's Chrome at a time.
//!
//! A step with `agent_settings.chrome` starts Claude Code with `--chrome`, and
//! the Claude in Chrome extension is attached to a single browser: two such
//! steps at once would click in the same tabs. Every run shares one fair
//! (first come, first served) lock; a step that has to wait says so on its
//! live output instead of failing.

use std::sync::LazyLock;

use tokio::sync::{Mutex, MutexGuard};

use super::steps::ProgressSender;

/// Shown on the live output of a step queued behind another Chrome step.
pub const WAITING_MESSAGE: &str =
    "⏳ Waiting for Chrome: another workflow step is driving the browser; this step starts when it finishes.\n";

/// The lock every Chrome step of this Kronn instance takes.
static CHROME: LazyLock<ChromeLock> = LazyLock::new(ChromeLock::default);

#[derive(Default)]
pub struct ChromeLock(Mutex<()>);

impl ChromeLock {
    /// Holds the browser until the returned guard drops. Free: taken at once,
    /// silently. Busy: `WAITING_MESSAGE` goes to `progress`, then the step
    /// waits its turn. Dropping the future (a cancelled run) leaves the queue.
    pub async fn acquire(&self, progress: Option<&ProgressSender>) -> MutexGuard<'_, ()> {
        if let Ok(guard) = self.0.try_lock() {
            return guard;
        }
        tracing::info!("Workflow step waits for Chrome: another step is driving the browser");
        if let Some(tx) = progress {
            let _ = tx.send(WAITING_MESSAGE.to_owned()).await;
        }
        self.0.lock().await
    }
}

/// The instance-wide lock: see [`ChromeLock::acquire`].
pub async fn acquire(progress: Option<&ProgressSender>) -> MutexGuard<'static, ()> {
    CHROME.acquire(progress).await
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn a_free_browser_is_taken_without_a_waiting_message() {
        let lock = ChromeLock::default();
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        let guard = lock.acquire(Some(&tx)).await;
        drop(guard);
        assert!(rx.try_recv().is_err(), "no wait, no message");
    }

    #[tokio::test]
    async fn chrome_steps_never_overlap_and_a_queued_one_says_it_waits() {
        let lock = Arc::new(ChromeLock::default());
        let inside = Arc::new(AtomicUsize::new(0));
        let max_inside = Arc::new(AtomicUsize::new(0));
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let first = lock.acquire(None).await;
        let mut steps = Vec::new();
        for _ in 0..4 {
            let (lock, inside, max_inside, tx) =
                (lock.clone(), inside.clone(), max_inside.clone(), tx.clone());
            steps.push(tokio::spawn(async move {
                let _guard = lock.acquire(Some(&tx)).await;
                let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                max_inside.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
                inside.fetch_sub(1, Ordering::SeqCst);
            }));
        }
        // Every queued step reports its wait while the first holds the browser.
        for _ in 0..4 {
            assert_eq!(rx.recv().await.as_deref(), Some(WAITING_MESSAGE));
        }
        assert_eq!(
            inside.load(Ordering::SeqCst),
            0,
            "nobody runs beside the holder"
        );
        drop(first);
        for step in steps {
            step.await.unwrap();
        }
        assert_eq!(
            max_inside.load(Ordering::SeqCst),
            1,
            "one Chrome step at a time"
        );
    }

    #[tokio::test]
    async fn a_cancelled_waiter_leaves_the_queue() {
        let lock = Arc::new(ChromeLock::default());
        let held = lock.acquire(None).await;
        let waiter = {
            let lock = lock.clone();
            tokio::spawn(async move {
                let _guard = lock.acquire(None).await;
            })
        };
        tokio::task::yield_now().await;
        waiter.abort();
        let _ = waiter.await;
        drop(held);
        let _guard = tokio::time::timeout(Duration::from_secs(1), lock.acquire(None))
            .await
            .expect("the browser is free again after a cancelled waiter");
    }
}
