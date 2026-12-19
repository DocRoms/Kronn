//! KT-2420 — short, bounded handoff for a caller polling an independent run.
//! Never written to disk. A hit is usable only after loading that exact live
//! history row. The HTTP handler masks it just like a persisted result.
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(120);

struct Entry {
    run_id: String,
    index: usize,
    output: Arc<str>,
    at: Instant,
}

#[derive(Default)]
struct Queue {
    entries: VecDeque<Entry>,
    bytes: usize,
}

impl Queue {
    fn prune(&mut self, incoming: usize, limit: usize) {
        while self
            .entries
            .front()
            .is_some_and(|entry| entry.at.elapsed() >= TTL || self.bytes + incoming > limit)
        {
            self.bytes -= self.entries.pop_front().unwrap().output.len();
        }
    }

    fn keep(&mut self, run_id: &str, index: usize, output: Arc<str>, limit: usize) {
        if output.len() > limit || output.is_empty() {
            return;
        }
        self.prune(output.len(), limit);
        self.bytes += output.len();
        self.entries.push_back(Entry {
            run_id: run_id.to_owned(),
            index,
            output,
            at: Instant::now(),
        });
    }
}

/// Per instance, shared by every clone of AppState. Only shortened steps enter.
#[derive(Default)]
pub struct RecentRunOutputs(Mutex<Queue>);

impl RecentRunOutputs {
    pub fn keep(&self, run_id: &str, index: usize, output: &str) {
        if output.len() <= MAX_BYTES {
            let output = Arc::from(output);
            if let Ok(mut queue) = self.0.lock() {
                queue.keep(run_id, index, output, MAX_BYTES);
            }
        }
    }

    pub fn get(&self, run_id: &str, index: usize) -> Option<Arc<str>> {
        let mut queue = self.0.lock().ok()?;
        queue.prune(0, MAX_BYTES);
        queue
            .entries
            .iter()
            .rev()
            .find(|entry| entry.run_id == run_id && entry.index == index)
            .map(|entry| Arc::clone(&entry.output))
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn handoff_is_scoped_bounded_and_expires_even_when_polled() {
        let cache = RecentRunOutputs::default();
        {
            let mut queue = cache.0.lock().unwrap();
            queue.keep("a", 0, "abcd".into(), 5);
            queue.keep("b", 1, "é".into(), 5);
            queue.keep("c", 1, "oversize".into(), 5);
            assert_eq!(queue.bytes, 2);
            assert_eq!(queue.entries.len(), 1);
        }
        assert!(cache.get("a", 0).is_none());
        assert!(cache.get("b", 0).is_none());
        assert!(cache.get("c", 1).is_none());
        assert_eq!(cache.get("b", 1).as_deref(), Some("é"));
        cache.0.lock().unwrap().entries[0].at -= TTL;
        assert!(cache.get("b", 1).is_none());
        assert_eq!(cache.0.lock().unwrap().bytes, 0);
    }
}
