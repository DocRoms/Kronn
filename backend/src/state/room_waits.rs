//! Observed long polls, scoped to this backend and its database. Joining,
//! reading metadata and zero-second peeks never establish a listener.
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

const GRACE: Duration = Duration::from_secs(30);
const RETENTION: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default)]
struct Observation {
    active: usize,
    resume_at: Option<Instant>,
    delivered: VecDeque<String>,
}

type Session = (String, i64);

#[derive(Default, Clone)]
pub struct RoomWaits(Arc<Mutex<HashMap<Session, Observation>>>);

pub struct WaitGuard {
    waits: RoomWaits,
    key: Session,
    pause: Duration,
}

impl RoomWaits {
    pub fn begin(&self, discussion: &str, session: i64) -> WaitGuard {
        let key = (discussion.to_owned(), session);
        let mut waits = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !waits.contains_key(&key) {
            waits.retain(|_, entry| entry.resume_at.is_none_or(|t| t.elapsed() < RETENTION));
        }
        let entry = waits.entry(key.clone()).or_default();
        entry.active += 1;
        entry.resume_at = None;
        WaitGuard {
            waits: self.clone(),
            key,
            pause: Duration::ZERO,
        }
    }

    /// Remember only addressed IDs offered to this session. A later turn
    /// might already exist when a response is sent, so a cursor is insufficient.
    /// A peek during work can carry a turn but never starts a wait.
    pub fn delivered<'a>(
        &self,
        discussion: &str,
        session: i64,
        ids: impl Iterator<Item = &'a str>,
    ) {
        let mut waits = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = waits.get_mut(&(discussion.to_owned(), session)) {
            for id in ids {
                if !entry.delivered.iter().any(|seen| seen == id) {
                    if entry.delivered.len() == 128 {
                        entry.delivered.pop_front();
                    }
                    entry.delivered.push_back(id.to_owned());
                }
            }
        }
    }

    /// The caller still needs to check for an outstanding addressed turn.
    pub fn gaps(&self, discussion: &str) -> HashMap<i64, HashSet<String>> {
        let waits = self.0.lock().unwrap_or_else(|e| e.into_inner());
        waits
            .iter()
            .filter(|((room, _), entry)| {
                room == discussion
                    && entry.active == 0
                    && entry
                        .resume_at
                        .is_some_and(|t| (GRACE..RETENTION).contains(&t.elapsed()))
            })
            .map(|((_, session), entry)| (*session, entry.delivered.iter().cloned().collect()))
            .collect()
    }
}

impl WaitGuard {
    /// An empty poll can legitimately sleep before its next poll.
    pub fn expect_pause(&mut self, pause: Duration) {
        self.pause = pause;
    }
}

impl Drop for WaitGuard {
    fn drop(&mut self) {
        let mut waits = self.waits.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = waits.get_mut(&self.key) {
            entry.active -= 1;
            if entry.active == 0 {
                entry.resume_at = Some(Instant::now() + self.pause);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn concurrent_waits_pacing_and_stale_observations() {
        let waits = RoomWaits::default();
        assert!(waits.gaps("d").is_empty());
        let background = waits.begin("d", 3);
        let mut second = waits.begin("d", 3);
        drop(background);
        tokio::time::advance(GRACE).await;
        assert!(waits.gaps("d").is_empty());
        second.expect_pause(Duration::from_secs(120));
        drop(second);
        tokio::time::advance(Duration::from_secs(149)).await;
        assert!(waits.gaps("d").is_empty());
        tokio::time::advance(Duration::from_secs(1)).await;
        assert!(waits.gaps("d").contains_key(&3));
        assert!(waits.gaps("other").is_empty());
        tokio::time::advance(RETENTION).await;
        assert!(waits.gaps("d").is_empty());
    }
}
