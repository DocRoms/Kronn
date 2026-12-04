//! KT-2226 — where a deferred lane warm-up stands, while it runs.
//!
//! Every wait of the warm-up (`task_worker_lane_warm`) has its own bound, but
//! those bounds were only kept by the code they bound: a wait that never
//! returned (no process left, nothing logged) held its execution in
//! `Provisioning` for hours, and nothing outside the warm-up thread could
//! tell. The beacon is what the outside reads: the step the warm-up is on,
//! since when, and how long that step may last before it counts as stalled.
//!
//! * The launch opens the beacon of its execution ([`open`]) once the warm-up
//!   is deferred, and it closes when that launch's warm-up ends.
//! * The warm-up thread is bound to it ([`bind_thread`]); the warm-up code then
//!   says which step it starts with [`mark`], which knows no execution.
//! * The launch's supervisor and the resilience watchdog read it ([`current`],
//!   [`stalled`]): a step older than its `stall_after` is past its own bound.
//!
//! Process-local on purpose: the warm-up it describes is too. A restart empties
//! it, which is when the boot recovery resumes the warm-up from the start.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use crate::models::WarmingStepKind;

/// The step a warm-up is on, as the outside reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmBeacon {
    pub step: WarmingStepKind,
    /// When the step started (shown to the principal).
    pub since: SystemTime,
    /// The same instant, monotonic (what the stall is judged on).
    pub started: Instant,
    /// How long one step may last before the warm-up counts as stalled: the
    /// warm-up's own bound plus a grace for what follows a bounded wait.
    pub stall_after: Duration,
    generation: u64,
}

impl WarmBeacon {
    /// Which opening of the beacon this is (see [`bind_thread`]).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// How long the current step has lasted at `now`.
    pub fn elapsed(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.started)
    }

    /// Whether the current step outlived its bound at `now`.
    pub fn is_stalled(&self, now: Instant) -> bool {
        self.elapsed(now) > self.stall_after
    }
}

fn beacons() -> &'static Mutex<HashMap<String, WarmBeacon>> {
    static BEACONS: OnceLock<Mutex<HashMap<String, WarmBeacon>>> = OnceLock::new();
    BEACONS.get_or_init(Default::default)
}

fn next_generation() -> u64 {
    static GENERATION: AtomicU64 = AtomicU64::new(1);
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

fn with_beacons<T>(f: impl FnOnce(&mut HashMap<String, WarmBeacon>) -> T) -> T {
    let mut beacons = beacons()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&mut beacons)
}

/// The beacon of one launch's warm-up; dropping it closes the beacon, unless a
/// later launch of the same execution opened its own since.
#[must_use = "the beacon closes when this is dropped"]
pub struct BeaconGuard {
    exec_id: String,
    generation: u64,
}

impl BeaconGuard {
    /// The generation a thread binds to (see [`bind_thread`]).
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl Drop for BeaconGuard {
    fn drop(&mut self) {
        with_beacons(|beacons| {
            if beacons
                .get(&self.exec_id)
                .is_some_and(|beacon| beacon.generation == self.generation)
            {
                beacons.remove(&self.exec_id);
            }
        });
    }
}

/// Open the beacon of `exec_id` on `step`, replacing any older one.
pub fn open(exec_id: &str, step: WarmingStepKind, stall_after: Duration) -> BeaconGuard {
    let generation = next_generation();
    with_beacons(|beacons| {
        beacons.insert(
            exec_id.to_string(),
            WarmBeacon {
                step,
                since: SystemTime::now(),
                started: Instant::now(),
                stall_after,
                generation,
            },
        )
    });
    BeaconGuard {
        exec_id: exec_id.to_string(),
        generation,
    }
}

/// [`open`] unless the execution already has a beacon: `None` then, and the
/// open one is left as it is (the launch that opened it owns it).
pub fn open_if_absent(
    exec_id: &str,
    step: WarmingStepKind,
    stall_after: Duration,
) -> Option<BeaconGuard> {
    if current(exec_id).is_some() {
        return None;
    }
    Some(open(exec_id, step, stall_after))
}

/// The open beacon of `exec_id`.
pub fn current(exec_id: &str) -> Option<WarmBeacon> {
    with_beacons(|beacons| beacons.get(exec_id).cloned())
}

/// The beacon of `exec_id` when its step outlived its bound at `now`.
pub fn stalled(exec_id: &str, now: Instant) -> Option<WarmBeacon> {
    current(exec_id).filter(|beacon| beacon.is_stalled(now))
}

/// Move `exec_id`'s open beacon to `step`, starting now. Nothing when no beacon
/// is open (a launch that did not defer its warm-up has none).
pub fn enter(exec_id: &str, step: WarmingStepKind) {
    with_beacons(|beacons| {
        if let Some(beacon) = beacons.get_mut(exec_id) {
            beacon.step = step;
            beacon.since = SystemTime::now();
            beacon.started = Instant::now();
        }
    });
}

/// [`enter`] for a given generation only: a warm-up thread a later launch
/// replaced moves nothing.
fn enter_generation(exec_id: &str, generation: u64, step: WarmingStepKind) {
    with_beacons(|beacons| {
        if let Some(beacon) = beacons
            .get_mut(exec_id)
            .filter(|beacon| beacon.generation == generation)
        {
            beacon.step = step;
            beacon.since = SystemTime::now();
            beacon.started = Instant::now();
        }
    });
}

thread_local! {
    static BOUND: RefCell<Option<(String, u64)>> = const { RefCell::new(None) };
}

/// The warm-up thread's binding to its execution's beacon; dropping it unbinds.
#[must_use = "the thread is unbound when this is dropped"]
pub struct ThreadBinding {
    previous: Option<(String, u64)>,
}

impl Drop for ThreadBinding {
    fn drop(&mut self) {
        let previous = self.previous.take();
        BOUND.with(|bound| *bound.borrow_mut() = previous);
    }
}

/// Bind the calling thread to the beacon of `exec_id` (the generation the
/// launch opened): [`mark`] on this thread moves it.
pub fn bind_thread(exec_id: &str, generation: Option<u64>) -> ThreadBinding {
    let generation = generation
        .or_else(|| current(exec_id).map(|beacon| beacon.generation))
        .unwrap_or(0);
    let previous = BOUND.with(|bound| bound.replace(Some((exec_id.to_string(), generation))));
    ThreadBinding { previous }
}

/// The warm-up on this thread starts `step`. Nothing on a thread that is not a
/// warm-up's (a test, the integration refresh).
pub fn mark(step: WarmingStepKind) {
    let bound = BOUND.with(|bound| bound.borrow().clone());
    if let Some((exec_id, generation)) = bound {
        enter_generation(&exec_id, generation, step);
    }
}

#[cfg(test)]
#[path = "warm_beacon_test.rs"]
mod tests;
