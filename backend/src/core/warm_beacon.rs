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
//! * The warm-up thread is bound to it through a [`Lease`] ([`bind_thread`]);
//!   the warm-up code then says which step it starts with [`mark`], which knows
//!   no execution. The launch itself moves it with [`enter`].
//! * The launch's supervisor and the resilience watchdog read it ([`current`],
//!   [`stalled`]): a step older than its `stall_after` is past its own bound.
//! * What is given up on stops acting: a [`revoke`]d thread (the launch goes on
//!   cold) and a [`retire`]d generation (the launch is parked) move nothing,
//!   should they wake up later.
//!
//! Process-local on purpose: the warm-up it describes is too. A restart empties
//! it, which is when the boot recovery resumes the warm-up from the start.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use crate::models::WarmingStepKind;

/// KT-2226 — what a warm-up step may take past the warm-up's own bound before
/// it counts as stalled: what follows a bounded wait (killing a build, cloning
/// a seed target, dating the lane's sources) is not bounded by it.
pub const WARM_STALL_GRACE: Duration = Duration::from_secs(10 * 60);

/// The step a warm-up is on, as the outside reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmBeacon {
    pub step: WarmingStepKind,
    /// When the step started (shown to the principal).
    pub since: SystemTime,
    /// The same instant, monotonic (what the stall is judged on).
    pub started: Instant,
    /// How long the current step may last before the warm-up counts as
    /// stalled: the warm-up's own bound plus a grace for what follows a bounded
    /// wait, plus what a step bounded on its own adds ([`mark_beyond`]).
    pub stall_after: Duration,
    /// `stall_after` as the beacon was opened: a step with no bound of its own.
    base: Duration,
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
                base: stall_after,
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

/// `generation`'s beacon of `exec_id` when its step outlived its bound at `now`.
pub fn stalled(exec_id: &str, generation: u64, now: Instant) -> Option<WarmBeacon> {
    current_of(exec_id, generation).filter(|beacon| beacon.is_stalled(now))
}

/// The open beacon of `exec_id` when it is still `generation`'s.
pub fn current_of(exec_id: &str, generation: u64) -> Option<WarmBeacon> {
    current(exec_id).filter(|beacon| beacon.generation == generation)
}

/// Move `exec_id`'s beacon to `step`, starting now, when it is still
/// `generation`'s: a launch a later one replaced, or one the watchdog retired
/// ([`retire`]), moves nothing.
pub fn enter(exec_id: &str, generation: u64, step: WarmingStepKind) {
    with_beacons(|beacons| {
        if let Some(beacon) = beacons
            .get_mut(exec_id)
            .filter(|beacon| beacon.generation == generation)
        {
            beacon.step = step;
            beacon.since = SystemTime::now();
            beacon.started = Instant::now();
            beacon.stall_after = beacon.base;
        }
    });
}

/// Generations [`retire`]d: their launch was parked, and what it still runs
/// writes nothing more (see [`is_retired`]). One number per park.
fn retired() -> &'static Mutex<std::collections::HashSet<u64>> {
    static RETIRED: OnceLock<Mutex<std::collections::HashSet<u64>>> = OnceLock::new();
    RETIRED.get_or_init(Default::default)
}

/// Whether `generation` was [`retire`]d: its launch was given up on by a park.
/// A generation merely replaced by a later launch's (a restart's resume) is not.
pub fn is_retired(generation: u64) -> bool {
    retired()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(&generation)
}

/// Close `exec_id`'s beacon when it is still `generation`'s: the launch that
/// opened it is given up on (parked). Whatever that launch still runs moves no
/// beacon any more, a later one included, and the generation stays known as
/// retired ([`is_retired`]). Returns whether it was closed.
pub fn retire(exec_id: &str, generation: u64) -> bool {
    retired()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .insert(generation);
    with_beacons(|beacons| {
        if beacons
            .get(exec_id)
            .is_some_and(|beacon| beacon.generation == generation)
        {
            beacons.remove(exec_id);
            true
        } else {
            false
        }
    })
}

// ─── The warm-up thread ───────────────────────────────────────────────────

/// Leases [`revoke`]d while their thread is still bound to them.
fn revoked() -> &'static Mutex<std::collections::HashSet<u64>> {
    static REVOKED: OnceLock<Mutex<std::collections::HashSet<u64>>> = OnceLock::new();
    REVOKED.get_or_init(Default::default)
}

/// Leases a thread is bound to right now.
fn live() -> &'static Mutex<Vec<Lease>> {
    static LIVE: OnceLock<Mutex<Vec<Lease>>> = OnceLock::new();
    LIVE.get_or_init(Default::default)
}

/// The leases of `exec_id`'s `generation` whose thread is still running (a
/// parked launch gives each of them up).
pub fn live_leases(exec_id: &str, generation: u64) -> Vec<Lease> {
    live()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .iter()
        .filter(|lease| lease.exec_id == exec_id && lease.generation == generation)
        .cloned()
        .collect()
}

fn is_revoked(lease: u64) -> bool {
    revoked()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .contains(&lease)
}

/// What one warm-up thread may move: its execution's beacon, of one
/// generation, for as long as its launch has not given that thread up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    exec_id: String,
    generation: u64,
    id: u64,
}

impl Lease {
    /// The lease of a thread that will warm `exec_id` for `generation`.
    pub fn new(exec_id: &str, generation: u64) -> Self {
        Self {
            exec_id: exec_id.to_string(),
            generation,
            id: next_generation(),
        }
    }

    /// Its identity (what a build permit taken on its thread is held under).
    pub fn id(&self) -> u64 {
        self.id
    }
}

/// KT-2226 — give up the thread of `lease`: its [`mark`]s move nothing any
/// more, while its launch carries on with the same beacon (a cold dispatch).
pub fn revoke(lease: &Lease) {
    // Under the beacons' lock, which a [`mark`] holds from its revocation check
    // to its move: once this returns, no mark of `lease` moves anything.
    let _beacons = beacons()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    // Under the live list's lock, as the binding's drop: a thread that already
    // ended leaves no revocation behind.
    let live = live()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if live.iter().any(|bound| bound.id == lease.id) {
        revoked()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(lease.id);
    }
}

thread_local! {
    static BOUND: RefCell<Option<Lease>> = const { RefCell::new(None) };
}

/// The warm-up thread's binding to its lease; dropping it unbinds.
#[must_use = "the thread is unbound when this is dropped"]
pub struct ThreadBinding {
    lease: u64,
    previous: Option<Lease>,
}

impl Drop for ThreadBinding {
    fn drop(&mut self) {
        let previous = self.previous.take();
        BOUND.with(|bound| *bound.borrow_mut() = previous);
        // The thread is done with it: a revocation has nothing left to stop.
        let mut live = live()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        live.retain(|lease| lease.id != self.lease);
        revoked()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&self.lease);
    }
}

/// Bind the calling thread to `lease`: [`mark`] on this thread moves its beacon.
pub fn bind_thread(lease: &Lease) -> ThreadBinding {
    live()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(lease.clone());
    let previous = BOUND.with(|bound| bound.replace(Some(lease.clone())));
    ThreadBinding {
        lease: lease.id,
        previous,
    }
}

/// The lease the calling thread is bound to, unless it was revoked.
pub(crate) fn current_lease() -> Option<u64> {
    BOUND
        .with(|bound| bound.borrow().as_ref().map(|lease| lease.id))
        .filter(|lease| !is_revoked(*lease))
}

/// The warm-up on this thread starts `step`. Nothing on a thread that is not a
/// warm-up's (a test, the integration refresh), nor on one given up on.
pub fn mark(step: WarmingStepKind) {
    mark_beyond(step, Duration::ZERO);
}

/// KT-2260 — [`mark`] for a step whose own bound exceeds the warm-up's by
/// `beyond`: a wait for a seed or a build slot, a seed build.
pub(crate) fn mark_beyond(step: WarmingStepKind, beyond: Duration) {
    let Some(lease) = BOUND.with(|bound| bound.borrow().clone()) else {
        return;
    };
    // The revocation is checked and the beacon moved under one lock, the one
    // [`revoke`] takes: a revocation lands before this mark or after its move.
    with_beacons(|beacons| {
        if is_revoked(lease.id) {
            return;
        }
        if let Some(beacon) = beacons
            .get_mut(&lease.exec_id)
            .filter(|beacon| beacon.generation == lease.generation)
        {
            beacon.step = step;
            beacon.since = SystemTime::now();
            beacon.started = Instant::now();
            beacon.stall_after = beacon.base.saturating_add(beyond);
        }
    });
}

/// KT-2226 — whether the calling warm-up thread was given up on ([`revoke`]d,
/// or its launch parked): what it still runs must not touch the lane any more.
/// `false` on a thread no warm-up is bound to.
pub(crate) fn thread_given_up() -> bool {
    BOUND
        .with(|bound| {
            bound
                .borrow()
                .as_ref()
                .map(|lease| (lease.id, lease.generation))
        })
        .is_some_and(|(id, generation)| is_revoked(id) || is_retired(generation))
}

#[cfg(test)]
#[path = "warm_beacon_test.rs"]
mod tests;
