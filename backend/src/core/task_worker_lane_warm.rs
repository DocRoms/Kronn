//! KT-1250 — a worker lane starts warm and compiles under a host-wide cap.
//!
//! KT-1246 gave every lane its own Cargo target, but an empty one: a worker
//! spent 38+ minutes compiling the dependency graph from cold, and four workers
//! doing it at once pushed the host's load average to 44. Two things fix that:
//!
//! * the lane target is seeded with a **copy-on-write clone** of the main
//!   checkout's warm `target/debug` (APFS `clonefile(2)`, a reflink elsewhere;
//!   where neither is supported the target stays empty, as before) so the
//!   worker only recompiles what it changes. A *lane* target is never a seed
//!   source: every worker may write its own lane target, and Kronn builds the
//!   seeded lane outside the worker sandbox, so a planted artifact would run
//!   as the host user (see [`seed_candidates`]);
//! * compilation pressure is capped: `CARGO_BUILD_JOBS` is injected into the
//!   lane environment, and the lane's first build — run by Kronn before the
//!   worker starts — goes through a host-wide gate, extra lanes queueing.
//!
//! Everything here is runtime-agnostic; [`crate::core::task_worker_env`] owns
//! the lane layout it works on.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::core::background_priority::Priority;
use crate::core::integration_seed::{
    self, RefreshRequest, SeedFetch, SeedInputs, SeedRefresh, SeedRunner, UsableSeed,
};
pub use crate::core::integration_seed_relocate::RelocationReport;
use crate::core::integration_seed_relocate::{self as relocation, Durability};
use crate::core::project_toolchains::{self, CargoMetadata, RustRoot};
use crate::core::rooted_fd;
use crate::core::seed_prune::{self, CargoLocks, PruneReport};
use crate::core::task_worker_env::{
    prepare_launch, ProbeCommand, ProbeRunner, ProcessProbeRunner, Provisioned, WorkerLane,
};
use crate::core::task_worker_lane_settings;
use crate::core::task_worker_root_marks::{self, RootMark, RootState};
pub use crate::core::task_worker_seed_align::SeedAlignment;
use crate::core::task_worker_seed_align::{self, AlignRequest, Assessment};
use crate::core::task_worker_seed_portable::{self, PortabilityReport};
use crate::core::task_worker_warm_plan::{self, PlannedBuild, WarmPlan};
use crate::core::task_worker_warm_skip::{self, WarmDecision, WarmSkip};
use crate::core::warm_beacon;
use crate::models::{WarmingRelocationReason, WarmingRelocationStatus, WarmingStepKind};

pub use crate::core::task_worker_lane_settings::{worker_build_jobs, BUILD_JOBS_OVERRIDE_ENV};
/// Overrides how many task workers may compile at once on this host.
pub const MAX_CONCURRENT_BUILDS_ENV: &str = crate::core::build_queue::LIMIT_ENV;
/// Overrides the first build's time limit, in seconds.
pub const FIRST_BUILD_TIMEOUT_ENV: &str = "KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS";

/// `task_execution_events.action` of the warm-start record (a sibling of the
/// `toolchain_capabilities` event, so the capability record keeps its shape).
pub const WARM_START_EVENT_ACTION: &str = "lane_warm_start";

/// KT-1742: 60 min, not 30. Even from a perfect seed, the `kronn` crate's own
/// two compiles (then a lib with a feature and the lib test binary; since KT-1744
/// only the latter) took 32 min 56 s at host load 14, so a 30-min bound killed a healthy warm-up
/// and threw its work away. See `docs/operations/worktree-build-artifacts.md`.
const DEFAULT_FIRST_BUILD_TIMEOUT: Duration = Duration::from_secs(60 * 60);

/// Written in a lane's target at the end of a successful first build.
const WARM_MARKER: &str = ".kronn-warm.json";
const DEBUG_DIR: &str = "debug";
/// Cargo's own advisory lock on a profile directory, held for a build's whole
/// duration (`<target>/debug/.cargo-lock`).
#[cfg(any(test, feature = "test-support"))]
const CARGO_BUILD_LOCK: &str = seed_prune::CARGO_BUILD_LOCK;
const TIMED_OUT_DETAIL_PREFIX: &str = "timed out after";
/// How a probe's detail starts when the runner refused it (the sandboxed runner,
/// `not run: …`) or could not start the program: not a verdict on a root.
const NOT_STARTED_PREFIXES: [&str; 2] = ["not run:", "cannot start"];
/// How often a queued first build looks at its cancellation.
const GATE_POLL: Duration = Duration::from_millis(100);

// ─── Settings ─────────────────────────────────────────────────────────────

/// How much compilation a worker may cause, resolved from the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WarmStartSettings {
    /// `CARGO_BUILD_JOBS` of every worker process.
    pub build_jobs: u32,
    /// Task workers that may run their first build at the same time.
    pub max_concurrent_builds: usize,
    pub first_build_timeout: Duration,
}

impl WarmStartSettings {
    pub fn from_host() -> Self {
        let var = |name: &str| {
            crate::core::child_env::var_os(name).and_then(|value| value.into_string().ok())
        };
        Self::resolve(
            var(BUILD_JOBS_OVERRIDE_ENV).as_deref(),
            Some(&crate::core::build_queue::limit().to_string()),
            var(FIRST_BUILD_TIMEOUT_ENV).as_deref(),
            task_worker_lane_settings::performance_cores(),
        )
    }

    /// [`WarmStartSettings::from_host`] with the first build's bound the owner
    /// configured (the project's own setting, else Settings > Workers). Order:
    /// project setting > global setting > `KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS`
    /// > built-in default; the environment variable only fills an unset config.
    pub(crate) fn from_host_with_timeout(configured: Option<Duration>) -> Self {
        Self::from_host().with_configured_timeout(configured)
    }

    /// The configured first-build bound, when there is one, replaces whatever
    /// the host's environment or the default gave.
    pub(crate) fn with_configured_timeout(mut self, configured: Option<Duration>) -> Self {
        if let Some(configured) = configured {
            self.first_build_timeout = configured;
        }
        self
    }

    /// The host's `KRONN_WORKER_FIRST_BUILD_TIMEOUT_SECS`, when set to a positive
    /// integer: what Settings > Workers shows under the field.
    pub fn first_build_timeout_env_secs() -> Option<u64> {
        crate::core::child_env::var_os(FIRST_BUILD_TIMEOUT_ENV)
            .and_then(|value| value.into_string().ok())
            .and_then(|raw| raw.trim().parse::<u64>().ok())
            .filter(|secs| *secs > 0)
    }

    /// The settings of the lane of `work_dir`: the host's, with the first
    /// build's bound of its project (the project's own setting, then Settings >
    /// Workers).
    pub fn for_worktree(work_dir: &Path) -> Self {
        let lane = work_dir
            .canonicalize()
            .ok()
            .and_then(|worktree| WorkerLane::for_worktree(&worktree).ok());
        match lane {
            Some(lane) => {
                let effective = crate::core::task_worker_lane_settings::effective_for(
                    &lane.worktree,
                    lane.main_checkout.as_deref(),
                );
                Self::from_host_with_timeout(effective.configured_first_build_timeout())
            }
            None => Self::from_host(),
        }
    }

    /// Pure resolution. Default jobs: half of the performance cores, so two
    /// compiling workers use what the host can really run in parallel. An
    /// override that is not a positive integer is ignored.
    pub fn resolve(
        jobs: Option<&str>,
        max_concurrent: Option<&str>,
        timeout_secs: Option<&str>,
        performance_cores: usize,
    ) -> Self {
        let positive = |value: Option<&str>| {
            value
                .and_then(|raw| raw.trim().parse::<u64>().ok())
                .filter(|value| *value > 0)
        };
        Self {
            build_jobs: task_worker_lane_settings::resolve_build_jobs(jobs, performance_cores),
            max_concurrent_builds: positive(max_concurrent)
                .map(|max| max as usize)
                .unwrap_or_else(|| crate::core::build_queue::default_limit(performance_cores)),
            first_build_timeout: positive(timeout_secs)
                .map(Duration::from_secs)
                .unwrap_or(DEFAULT_FIRST_BUILD_TIMEOUT),
        }
    }
}

// ─── Host-wide build gate ─────────────────────────────────────────────────

/// A counting semaphore over the first builds of the task workers.
pub struct BuildGate {
    state: Mutex<GateState>,
    released: Condvar,
}

/// The slots of a [`BuildGate`].
struct GateState {
    running: usize,
    /// KT-2226 — permits taken on a warm-up thread, with that thread's lease
    /// (`warm_beacon::Lease`): a launch that gives the thread up frees them.
    leased: Vec<(u64, u64)>,
    /// Permits whose slot was freed by [`BuildGate::forfeit`] while their
    /// thread still holds them: dropping one frees nothing more.
    forfeited: Vec<u64>,
    tickets: Vec<(u64, crate::core::build_queue::Ticket)>,
}

/// Held for the duration of one first build; dropping it frees the slot.
pub struct BuildPermit<'a> {
    gate: &'a BuildGate,
    id: u64,
}

impl BuildGate {
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(GateState {
                running: 0,
                leased: Vec::new(),
                forfeited: Vec::new(),
                tickets: Vec::new(),
            }),
            released: Condvar::new(),
        }
    }

    /// Builds currently holding a permit.
    pub fn running(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).running
    }

    /// One more slot taken, under `state`'s lock.
    fn permit(&self, state: &mut GateState) -> BuildPermit<'_> {
        static PERMITS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = PERMITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        state.running += 1;
        if let Some(lease) = warm_beacon::current_lease() {
            state.leased.push((id, lease));
        }
        BuildPermit { gate: self, id }
    }

    /// KT-2226 — free the slots of the permits taken on the thread of `lease`,
    /// which its launch gave up on: a thread that never returns would keep them
    /// (and lower the cap of every lane) until the process exits. Returns how
    /// many were freed.
    pub fn forfeit(&self, lease: u64) -> usize {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let (freed, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut state.leased)
            .into_iter()
            .partition(|(_, held_by)| *held_by == lease);
        state.leased = kept;
        for (id, _) in &freed {
            state.running = state.running.saturating_sub(1);
            state.forfeited.push(*id);
            state.tickets.retain(|(serial, _)| serial != id);
        }
        if !freed.is_empty() {
            self.released.notify_all();
        }
        freed.len()
    }

    /// How many slots the thread of `lease` holds now (freed ones excluded).
    pub fn held_by(&self, lease: u64) -> usize {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .leased
            .iter()
            .filter(|(_, held_by)| *held_by == lease)
            .count()
    }

    pub fn try_acquire(&self, limit: usize) -> Option<BuildPermit<'_>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.running >= limit.max(1) {
            return None;
        }
        Some(self.permit(&mut state))
    }

    /// Take a slot, waiting for one when `limit` builds are already running.
    /// `on_wait` is called once, before the wait, with the number of builds
    /// ahead — the caller says so in the worker's room.
    pub fn acquire(&self, limit: usize, on_wait: impl FnOnce(usize)) -> BuildPermit<'_> {
        let limit = limit.max(1);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.running >= limit {
            on_wait(state.running);
            while state.running >= limit {
                state = self.released.wait(state).unwrap_or_else(|e| e.into_inner());
            }
        }
        self.permit(&mut state)
    }
}

/// How a bounded, cancellable wait for the gate ended.
pub enum GateWait<'a> {
    Acquired(BuildPermit<'a>),
    /// No slot freed within the bound.
    TimedOut,
    /// The wait was cancelled (the execution was cancelled while it queued).
    Cancelled,
}

impl BuildGate {
    /// [`BuildGate::acquire`] that gives up after `max_wait`, so a queue that
    /// never drains cannot hold a worker in `Provisioning` forever, and that
    /// stops waiting as soon as `cancel` fires, taking no slot.
    pub(crate) fn acquire_within(
        &self,
        cwd: &Path,
        limit: usize,
        max_wait: Duration,
        cancel: &CancellationToken,
        on_wait: impl FnOnce(usize),
    ) -> GateWait<'_> {
        let limit = limit.max(1);
        let deadline = Instant::now() + max_wait;
        let mut on_wait = Some(on_wait);
        // Keep the cross-process ticket in GateState so a revoked warming
        // lease releases both slots even if its thread never returns.
        let mut ticket = None;
        if std::ptr::eq(self, host_build_gate()) {
            let mut request = match crate::core::build_queue::Ticket::new(cwd, "lane warm-up") {
                Ok(request) => request,
                Err(error) => {
                    tracing::warn!(%error, "cannot enter the host build queue");
                    return GateWait::TimedOut;
                }
            };
            loop {
                if cancel.is_cancelled() {
                    return GateWait::Cancelled;
                }
                match request.poll() {
                    Ok(None) => break,
                    Ok(Some(reason)) => {
                        if let Some(announce) = on_wait.take() {
                            tracing::info!(%reason, "lane queued for a build slot");
                            announce(limit);
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, "cannot read the host build queue");
                        return GateWait::TimedOut;
                    }
                }
                let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                    return GateWait::TimedOut;
                };
                std::thread::sleep(left.min(GATE_POLL));
            }
            ticket = Some(request);
        }
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if cancel.is_cancelled() {
            return GateWait::Cancelled;
        }
        if state.running >= limit {
            if let Some(announce) = on_wait {
                announce(state.running);
            }
            while state.running >= limit {
                if cancel.is_cancelled() {
                    return GateWait::Cancelled;
                }
                let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                    return GateWait::TimedOut;
                };
                state = self
                    .released
                    .wait_timeout(state, remaining.min(GATE_POLL))
                    .unwrap_or_else(|e| e.into_inner())
                    .0;
            }
        }
        let permit = self.permit(&mut state);
        if let Some(request) = ticket {
            state.tickets.push((permit.id, request));
        }
        GateWait::Acquired(permit)
    }
}

impl Default for BuildGate {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for BuildPermit<'_> {
    fn drop(&mut self) {
        let mut state = self.gate.state.lock().unwrap_or_else(|e| e.into_inner());
        // Forfeited: its slot was freed when its thread was given up on.
        if let Some(at) = state.forfeited.iter().position(|id| *id == self.id) {
            state.forfeited.swap_remove(at);
            return;
        }
        state.tickets.retain(|(id, _)| *id != self.id);
        state.leased.retain(|(id, _)| *id != self.id);
        state.running = state.running.saturating_sub(1);
        self.gate.released.notify_one();
    }
}

/// The gate every task worker of this backend process goes through.
pub fn host_build_gate() -> &'static BuildGate {
    static GATE: BuildGate = BuildGate::new();
    &GATE
}

// ─── The record ───────────────────────────────────────────────────────────

/// Where a warm lane's `debug/` came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SeedSourceKind {
    /// The main checkout's `target/`: no worker's sandbox can write it.
    MainCheckout,
    /// KT-1727 — Kronn's own seed of the integration branch, built at its tip
    /// with the lane's first-build commands ([`crate::core::integration_seed`]).
    IntegrationSeed,
    /// Journal rows written before lane-to-lane seeding was removed (a lane
    /// target is writable by its worker). Never produced.
    #[serde(other)]
    Retired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SeedOutcome {
    /// `debug/` was cloned (copy-on-write) from `source`.
    Cloned {
        source: PathBuf,
        kind: SeedSourceKind,
        clone_ms: u64,
        /// KT-1691 — what pruning the seed to its latest build removed before
        /// this clone (nothing when it had no stale artifact, `None` when it
        /// was not pruned).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pruned: Option<PruneReport>,
        /// KT-1742 — whether the seed was built with the lane's compiler
        /// environment before this clone (`aligned: true`), could not be
        /// (`false`, with why) or was not attempted (`skipped(<reason>)`). The
        /// first Rust root's; every root's is in `WarmStartRecord::crates`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        aligned: Option<SeedAlignment>,
    },
    /// The lane target already had a `debug/`; left untouched.
    AlreadyPresent,
    /// No warm target is available to clone from.
    NoSource {
        reason: String,
    },
    /// A source exists but the file system cannot clone it: the lane starts
    /// empty (a full copy would cost the disk it is meant to save).
    Unsupported {
        reason: String,
    },
    NotApplicable {
        reason: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum FirstBuild {
    Succeeded {
        duration_ms: u64,
    },
    Failed {
        duration_ms: u64,
        detail: String,
    },
    TimedOut {
        duration_ms: u64,
    },
    /// The execution was cancelled while the build queued or ran: the process
    /// was stopped and its gate slot freed.
    Cancelled {
        duration_ms: u64,
    },
    Skipped {
        reason: String,
    },
    /// KT-2034 — a root that cannot compile in a lane (it reads at compile time a
    /// build output the lane does not have): not run, and the other roots warm.
    NotWarmable {
        reason: String,
    },
    /// KT-2226 — the warm-up was given up on because `step` made no progress
    /// for `duration_ms`, past its bound. The step may come before any build
    /// (a seed clone, the gate): this is no build's timeout.
    Stalled {
        step: WarmingStepKind,
        duration_ms: u64,
    },
    /// KT-2260 — the wait for the integration seed or a build slot ran out of
    /// its own bound: nothing was built, and the launch fails with `detail`.
    WaitExceeded {
        waited_ms: u64,
        detail: String,
    },
}

/// The reason of a root left alone because the lane already built it.
pub const ALREADY_BUILT_REASON: &str = "already built for this Cargo.lock and compiler environment";

/// KT-2260 — why a lane whose wait for a build slot ran out is not built.
pub const WAIT_EXCEEDED: &str = "the wait for the integration seed or a build slot was exceeded";

impl WarmedCrate {
    /// Whether the worker finds this root warm: built now or before.
    pub fn is_warm(&self) -> bool {
        match &self.build {
            FirstBuild::Succeeded { .. } => true,
            FirstBuild::Skipped { reason } => reason == ALREADY_BUILT_REASON,
            _ => false,
        }
    }
}

/// What starting a lane warm did, journalled on the execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarmStartRecord {
    /// SHA-256 of the worktree's `Cargo.lock`, when it has one.
    pub lock_hash: Option<String>,
    pub seed: SeedOutcome,
    pub build_jobs: u32,
    pub first_build: FirstBuild,
    /// How long the first build waited for a slot of the host's gate.
    pub queued_ms: u64,
    /// KT-1637 — how long provisioning the lane took (Cargo home, caches).
    /// `None` when the lane was not provisioned or the row predates the timing.
    #[serde(default)]
    pub provision_ms: Option<u64>,
    /// KT-1637 — how long seeding the lane target took
    /// (`SeedOutcome::Cloned::clone_ms` is the clone alone). `None` when no seed
    /// was attempted or the row predates the timing.
    #[serde(default)]
    pub seed_ms: Option<u64>,
    /// KT-1742 — what each Rust root of the repository (or the project's
    /// declared first-build command) did: where its seed was, whether it was
    /// aligned, how its build ended. `first_build` is their aggregate.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub crates: Vec<WarmedCrate>,
    /// KT-1980 — set when the lane was not warmed because none of the
    /// execution's validations can start a build ([`task_worker_warm_skip`]):
    /// the rule's reason, the validations it read and the build binaries a
    /// later gate is checked against.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped_by_validations: Option<WarmSkip>,
    /// KT-1727 — what the validations said to build, when they could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warm_plan: Option<WarmPlan>,
    /// KT-1727 — whether the integration branch's seed was used, and why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integration_seed: Option<IntegrationSeedUse>,
    /// KT-1727 — the cloned units dropped because they name the checkout the
    /// seed was built in, and how many lane sources took the seed's mtimes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_portability: Option<SeedPortability>,
    /// KT-2244 — the lane target's build outputs that named another target (the
    /// seed's, the owner's, a build directory of a seed gone since), rewritten
    /// to name the lane's, and the units that build again instead. Whenever
    /// the warm-up looked: a clone, or a lane target already there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relocation: Option<RelocationReport>,
    /// KT-2244 — what that check came to: the lane relocated, left as it was,
    /// or removed. `None` in a record written before it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relocation_status: Option<WarmingRelocationStatus>,
}

/// KT-1727 — the integration seed's part in a warm-up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationSeedUse {
    pub branch: String,
    pub used: bool,
    pub detail: String,
    /// The refresh this warm-up ran first, when the seed was not at the tip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<SeedRefresh>,
}

/// KT-1727 — what of a cloned seed is valid at the lane's path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeedPortability {
    /// The checkout the seed was built in.
    pub built_in: PathBuf,
    pub units: usize,
    pub dropped: usize,
    /// The first dropped units, for the journal.
    pub dropped_sample: Vec<String>,
    /// Lane sources given the seed checkout's mtimes (`None`: not attempted).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtimes_aligned: Option<usize>,
}

impl SeedPortability {
    fn of(built_in: &Path, report: PortabilityReport, mtimes_aligned: Option<usize>) -> Self {
        Self {
            built_in: built_in.to_path_buf(),
            units: report.units,
            dropped: report.dropped.len(),
            dropped_sample: report.dropped.into_iter().take(12).collect(),
            mtimes_aligned,
        }
    }
}

/// One Rust root (a workspace root or a standalone crate, found from the
/// manifests) or the declared first-build command, as warmed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WarmedCrate {
    /// The root's directory relative to the repository (`.` for the root
    /// itself), or `command` for a declared first-build command.
    pub path: String,
    /// Its seed: the target directory `cargo metadata` gave for the root in the
    /// main checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed_target: Option<PathBuf>,
    pub seed_aligned: SeedAlignment,
    pub build: FirstBuild,
}

impl WarmStartRecord {
    /// The warming sub-steps this record timed (KT-1637), in the order they run.
    /// A step that did not run is absent, never reported as zero: a lane with no
    /// first build has no gate wait, a lane the warm-up never prepared has no seed.
    pub fn timed_steps(&self) -> Vec<(WarmingStepKind, u64)> {
        let mut steps = Vec::new();
        if let Some(provision_ms) = self.provision_ms {
            steps.push((WarmingStepKind::LaneProvision, provision_ms));
        }
        // Only an outcome that went looking at a warm target spent seed time; a
        // row journalled before `seed_ms` still knows its clone.
        let seed_ms = match &self.seed {
            SeedOutcome::Cloned { clone_ms, .. } => Some(self.seed_ms.unwrap_or(*clone_ms)),
            SeedOutcome::AlreadyPresent | SeedOutcome::Unsupported { .. } => self.seed_ms,
            SeedOutcome::NoSource { .. } | SeedOutcome::NotApplicable { .. } => None,
        };
        // KT-2244 — the relocation ran within the seed time: told apart.
        let relocation_ms = self.relocation.as_ref().map(|report| report.duration_ms);
        if let Some(seed_ms) = seed_ms {
            let clone_ms = seed_ms.saturating_sub(relocation_ms.unwrap_or(0));
            steps.push((WarmingStepKind::SeedClone, clone_ms));
        }
        if let Some(relocation_ms) = relocation_ms {
            steps.push((WarmingStepKind::OutputRelocation, relocation_ms));
        }
        // A build cancelled in the queue never started: it has no build time.
        let build_ms = match &self.first_build {
            FirstBuild::Succeeded { duration_ms }
            | FirstBuild::Failed { duration_ms, .. }
            | FirstBuild::TimedOut { duration_ms } => Some(*duration_ms),
            FirstBuild::Cancelled { duration_ms } => Some(*duration_ms).filter(|ms| *ms > 0),
            FirstBuild::Skipped { .. }
            | FirstBuild::NotWarmable { .. }
            | FirstBuild::Stalled { .. }
            | FirstBuild::WaitExceeded { .. } => None,
        };
        // A build that was skipped after waiting for a slot (the queue did not
        // drain) still spent that wait.
        if build_ms.is_some() || self.queued_ms > 0 {
            steps.push((WarmingStepKind::GateWait, self.queued_ms));
        }
        if let Some(duration_ms) = build_ms {
            steps.push((WarmingStepKind::FirstBuild, duration_ms));
        }
        steps
    }

    fn not_applicable(reason: &str, build_jobs: u32) -> Self {
        Self {
            lock_hash: None,
            seed: SeedOutcome::NotApplicable {
                reason: reason.into(),
            },
            build_jobs,
            first_build: FirstBuild::Skipped {
                reason: reason.into(),
            },
            queued_ms: 0,
            provision_ms: None,
            seed_ms: None,
            crates: Vec::new(),
            skipped_by_validations: None,
            warm_plan: None,
            integration_seed: None,
            seed_portability: None,
            relocation: None,
            relocation_status: None,
        }
    }

    /// KT-2226 — the record of a warm-up given up on because `step` outlived
    /// its bound (no progress for `duration_ms`): the worker starts on the lane
    /// as it is (cold).
    pub fn abandoned(
        reason: &str,
        build_jobs: u32,
        step: WarmingStepKind,
        duration_ms: u64,
    ) -> Self {
        Self {
            first_build: FirstBuild::Stalled { step, duration_ms },
            ..Self::not_applicable(reason, build_jobs)
        }
    }

    /// KT-1980 — a lane the warm-skip rule left cold: no seed alignment, no
    /// seed clone, no first build; the reason names the rule and the validations.
    pub fn skipped_by_validations(skip: WarmSkip, build_jobs: u32) -> Self {
        Self {
            skipped_by_validations: Some(skip.clone()),
            ..Self::not_applicable(&skip.reason, build_jobs)
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
struct WarmMarker {
    lock_hash: String,
    completed_unix: u64,
    /// The `CARGO_HOME` the build ran under. Cargo fingerprints a registry
    /// crate by the absolute path of its sources, so a target is only reusable
    /// under the same home: a clone made under another one recompiles every
    /// dependency (measured on this host: no reuse at all).
    #[serde(default)]
    cargo_home: Option<PathBuf>,
    /// KT-1742 — what each root did in this lane, per root: one root's success
    /// survives another's failure. Empty in a marker written before.
    #[serde(default)]
    roots: Vec<RootMark>,
}

/// Which Cargo home a lane's builds run under, for judging whether a warm
/// target can be reused by it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeKey {
    /// The `CARGO_HOME` of the lane's environment; `None` leaves Cargo's host
    /// default, which is the home the main checkout's builds use.
    cargo_home: Option<PathBuf>,
    /// Whether the main checkout's `target/` was built under that same home.
    main_checkout_reusable: bool,
}

impl HomeKey {
    pub fn of(lane: &WorkerLane, provisioned: &Provisioned) -> Self {
        let private = provisioned.cargo_home_ready && provisioned.shared_cargo_home.is_none();
        Self {
            cargo_home: lane.effective_cargo_home(provisioned),
            main_checkout_reusable: !private,
        }
    }
}

// ─── Seeding ──────────────────────────────────────────────────────────────

/// Clones the tree at the first path to the (absent) second one, atomically
/// and copy-on-write, or fails. Injectable so the fallback is testable.
pub type CloneTree<'a> = &'a dyn Fn(&Path, &Path) -> io::Result<()>;

/// A source that is a link would be cloned as one, or through.
#[cfg(unix)]
fn source_is_not_a_link(source: &Path) -> io::Result<()> {
    if std::fs::symlink_metadata(source).is_ok_and(|meta| !meta.is_symlink()) {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        format!("{} is a link or is missing", source.display()),
    ))
}

/// APFS `clonefile(2)`: the whole tree in one call, no data copied.
#[cfg(target_os = "macos")]
pub fn clone_tree(source: &Path, destination: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    const CLONE_NOFOLLOW: u32 = 0x0001;
    source_is_not_a_link(source)?;
    unsafe extern "C" {
        fn clonefile(src: *const libc::c_char, dst: *const libc::c_char, flags: u32)
            -> libc::c_int;
    }
    let to_c = |path: &Path| {
        std::ffi::CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))
    };
    let (source, destination) = (to_c(source)?, to_c(destination)?);
    // SAFETY: both pointers are valid NUL-terminated strings for the call.
    let status = unsafe { clonefile(source.as_ptr(), destination.as_ptr(), CLONE_NOFOLLOW) };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// A reflink where the file system supports it (`cp --reflink=always` fails
/// rather than copying, which is exactly the fallback this needs).
#[cfg(all(unix, not(target_os = "macos")))]
pub fn clone_tree(source: &Path, destination: &Path) -> io::Result<()> {
    cp_reflink_tree(std::ffi::OsStr::new("cp"), source, destination)
}

/// [`clone_tree`] through the `cp` at `cp` (a test gives a stand-in).
#[cfg(any(
    all(unix, not(target_os = "macos")),
    all(unix, any(test, feature = "test-support"))
))]
fn cp_reflink_tree(cp: &std::ffi::OsStr, source: &Path, destination: &Path) -> io::Result<()> {
    source_is_not_a_link(source)?;
    // Like `clonefile(2)`: `cp` would copy into an existing directory.
    if destination.symlink_metadata().is_ok() {
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    // The C locale: `cp` says a full disk in English, whatever the owner's
    // `LANG` (`cp_failure` reads it so).
    let output = crate::core::cmd::sync_cmd(cp, crate::core::child_env::ChildRoute::Tool)
        .env("LC_ALL", "C")
        .args(["-a", "--reflink=always", "--"])
        .arg(source)
        .arg(destination)
        .output()?;
    if output.status.success() {
        return Ok(());
    }
    // `cp` creates the directories before its first reflink fails: a failed
    // clone must leave nothing, as `clonefile(2)` does.
    let _ = std::fs::remove_dir_all(destination);
    Err(cp_failure(&String::from_utf8_lossy(&output.stderr)))
}

/// What a failed `cp --reflink=always` says: a full disk or a spent quota as
/// such (KT-2244: they say nothing of the lane), anything else as no reflink.
#[cfg(any(
    all(unix, not(target_os = "macos")),
    all(unix, any(test, feature = "test-support"))
))]
fn cp_failure(stderr: &str) -> io::Error {
    let stderr = stderr.trim();
    let code = if stderr.contains("No space left on device") {
        Some(libc::ENOSPC)
    } else if stderr.contains("Disk quota exceeded") {
        Some(libc::EDQUOT)
    } else {
        None
    };
    match code {
        Some(code) => io::Error::new(
            io::Error::from_raw_os_error(code).kind(),
            CpFailure {
                code,
                stderr: stderr.to_string(),
            },
        ),
        None => io::Error::new(io::ErrorKind::Unsupported, stderr.to_string()),
    }
}

/// A `cp` failure that carries its errno, so `out_of_space` reads it.
#[cfg(unix)]
#[derive(Debug)]
struct CpFailure {
    code: i32,
    stderr: String,
}

#[cfg(unix)]
impl std::fmt::Display for CpFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.stderr)
    }
}

#[cfg(unix)]
impl std::error::Error for CpFailure {}

/// The errno a `cp` failure carries, for [`relocation::out_of_space`].
#[cfg(unix)]
pub(crate) fn cp_errno(error: &io::Error) -> Option<i32> {
    error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<CpFailure>())
        .map(|failure| failure.code)
}

#[cfg(not(unix))]
pub fn clone_tree(_source: &Path, _destination: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "copy-on-write cloning is not implemented on this platform",
    ))
}

#[derive(Debug, Clone)]
struct SeedCandidate {
    /// The target directory (holding `debug/`).
    target: PathBuf,
    kind: SeedSourceKind,
}

/// A lane's marker, never read through a link nor from a FIFO (KT-2131).
fn read_marker(target: &Path) -> Option<WarmMarker> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    let mut file = options.open(target.join(WARM_MARKER)).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    io::Read::read_to_end(&mut file, &mut bytes).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// The sources a lane may be seeded from: the main checkout's own targets (one
/// per Rust root, each resolved by `cargo metadata` in the MAIN checkout) that
/// hold a `debug/` built under a Cargo home this lane shares.
///
/// **Never another lane's target.** Each worker's sandbox may write its own
/// lane target (and the marker in it); Kronn then builds the seeded lane
/// OUTSIDE that sandbox. A worker that planted a proc-macro or a build artifact
/// with a newer mtime in its `debug/` (Cargo trusts mtimes, not contents) would
/// get it loaded by that build and run as the host user. A main checkout's
/// target is outside every worker's write roots (its worktree and its own lane
/// target), and the target is asked of Cargo in the main checkout, where only the
/// owner's `.cargo/config.toml` speaks: a worker's edit of its own worktree's
/// configuration cannot point the seed anywhere.
fn seed_candidates(lane: &WorkerLane, home: &HomeKey, targets: &[PathBuf]) -> Vec<SeedCandidate> {
    if lane.main_checkout.is_none() {
        return Vec::new();
    }
    let mut candidates: Vec<SeedCandidate> = Vec::new();
    for target in targets {
        let source = target.join(DEBUG_DIR);
        // Belt and braces for the layout: whatever the worker may write is never a source.
        let writable_by_the_worker = lane
            .write_roots()
            .iter()
            .any(|root| source.starts_with(root));
        let known = candidates
            .iter()
            .any(|candidate| candidate.target == *target);
        if writable_by_the_worker || !home.main_checkout_reusable || !source.is_dir() || known {
            continue;
        }
        candidates.push(SeedCandidate {
            target: target.clone(),
            kind: SeedSourceKind::MainCheckout,
        });
    }
    candidates
}

/// The package names the main checkout's `Cargo.lock` files list (one per Rust
/// root, wherever it is in the repository: a checkout may hold several
/// workspaces), or `None` when none could be read.
fn main_checkout_locked_packages(lane: &WorkerLane) -> Option<std::collections::HashSet<String>> {
    let main = lane.main_checkout.as_ref()?;
    let texts: Vec<String> = project_toolchains::rust_roots(main)
        .iter()
        .filter_map(|root| std::fs::read_to_string(root.manifest_dir.join("Cargo.lock")).ok())
        .collect();
    seed_prune::locked_package_names(texts.iter().map(String::as_str))
}

/// Merge a further seed's `debug/` into the lane's, entry by entry: what a
/// repository with several workspaces, each with its own target, needs, since
/// the lane has one `debug/`. Cargo names every unit's files by a hash, so two
/// seeds' entries do not collide; what the lane already holds is kept.
fn merge_seed(source: &Path, destination: &Path, clone: CloneTree<'_>) -> io::Result<usize> {
    let mut cloned = 0;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        if seed_prune::CARGO_LOCKS
            .iter()
            .any(|lock| entry.file_name() == *lock)
        {
            continue;
        }
        let target = destination.join(entry.file_name());
        if target.symlink_metadata().is_err() {
            clone(&entry.path(), &target)?;
            cloned += 1;
        } else if entry.file_type()?.is_dir() && target.is_dir() {
            for child in std::fs::read_dir(entry.path())? {
                let child = child?;
                let child_target = target.join(child.file_name());
                if child_target.symlink_metadata().is_err() {
                    clone(&child.path(), &child_target)?;
                    cloned += 1;
                }
            }
        }
    }
    Ok(cloned)
}

/// Seed `lane`'s `debug/` from the best warm source of `targets`. Never raises:
/// the outcome says what happened and an unseedable lane just starts empty.
/// KT-2244 — with what relocating the clone to the lane target did.
fn seed_lane(
    lane: &WorkerLane,
    home: &HomeKey,
    targets: &[PathBuf],
    clone: CloneTree<'_>,
) -> (
    SeedOutcome,
    Option<PortabilityReport>,
    Option<RelocationReport>,
) {
    let mut relocated = None;
    let (outcome, report) = seed_lane_into(lane, home, targets, clone, &mut relocated);
    (outcome, report, relocated)
}

fn seed_lane_into(
    lane: &WorkerLane,
    home: &HomeKey,
    targets: &[PathBuf],
    clone: CloneTree<'_>,
    relocated: &mut Option<RelocationReport>,
) -> (SeedOutcome, Option<PortabilityReport>) {
    let destination = lane.cargo_target_dir.join(DEBUG_DIR);
    if destination.exists() {
        return (SeedOutcome::AlreadyPresent, None);
    }
    let candidates = seed_candidates(lane, home, targets);
    if candidates.is_empty() {
        let reason = if home.main_checkout_reusable {
            "the main checkout has no target/debug (lane targets are never a seed source)"
        } else {
            "the main checkout's target was built under the host's CARGO_HOME, which this \
             lane does not use (lane targets are never a seed source)"
        };
        return (
            SeedOutcome::NoSource {
                reason: reason.into(),
            },
            None,
        );
    }
    if warm_beacon::thread_given_up() {
        return (
            SeedOutcome::NoSource {
                reason: GIVEN_UP_SEEDING.into(),
            },
            None,
        );
    }
    let Some(staging) = private_staging(lane) else {
        return (
            SeedOutcome::NoSource {
                reason: no_staging_reason(),
            },
            None,
        );
    };
    let mut skipped: Vec<String> = Vec::new();
    let mut unsupported: Option<String> = None;
    let mut seeded: Option<SeedOutcome> = None;
    for candidate in candidates {
        let source = candidate.target.join(DEBUG_DIR);
        // KT-1691 — prune the seed to its latest build first: Cargo never removes
        // an old artifact, and every lane would clone (then rewrite) all of it.
        // Cargo's own build lock is taken exclusively for that, so a seed a build
        // is writing is never pruned nor cloned; it is then held shared for the
        // clone, so a build that starts waits.
        let (lock, pruned) = match seed_prune::prune_and_lock_shared(
            &source,
            main_checkout_locked_packages(lane).as_ref(),
        ) {
            Ok((lock, report)) => (lock, Some(report)),
            Err(reason) => {
                skipped.push(format!("{}: {reason}", candidate.target.display()));
                continue;
            }
        };
        if let Some(report) = pruned.as_ref().filter(|report| report.removed_entries > 0) {
            tracing::info!(
                seed = %source.display(),
                units = report.removed_units,
                entries = report.removed_entries,
                bytes = report.removed_bytes,
                "pruned stale artifacts from the seed build dir before cloning it"
            );
        }
        if seeded.is_some() {
            // KT-1742 — a further workspace's target: its units join the lane's.
            let merged = merge_seed(&source, &staging, clone);
            lock.unlock();
            if let Err(error) = merged {
                tracing::warn!(
                    seed = %source.display(),
                    "a further seed target could not be merged into the lane: {error}"
                );
            }
            continue;
        }
        let _ = std::fs::remove_dir_all(&staging);
        let started = Instant::now();
        let cloned = clone(&source, &staging);
        lock.unlock();
        match cloned {
            Ok(()) => {
                seeded = Some(SeedOutcome::Cloned {
                    source: candidate.target,
                    kind: candidate.kind,
                    clone_ms: started.elapsed().as_millis() as u64,
                    pruned,
                    aligned: None,
                });
            }
            Err(error) => {
                let _ = std::fs::remove_dir_all(&staging);
                unsupported = Some(format!(
                    "cannot clone {}: {error}",
                    candidate.target.display()
                ));
                // The file system cannot clone: no other source will do better.
                break;
            }
        }
    }
    if let Some(seeded) = seeded {
        // The owner's target is not the lane's to trust: a symlink in it is not taken.
        let linked = match task_worker_seed_portable::first_symlink(&staging) {
            Ok(None) => None,
            Ok(Some(link)) => Some(format!("it holds a symlink ({})", link.display())),
            Err(error) => Some(format!("it cannot be checked ({error})")),
        };
        if let Some(what) = linked {
            let _ = std::fs::remove_dir_all(&staging);
            return (
                SeedOutcome::NoSource {
                    reason: format!("the main checkout's target is not cloned: {what}"),
                },
                None,
            );
        }
        // KT-1727 — the main checkout's workspace units name its files: dropped in
        // the private copy, before it becomes the lane's.
        let report = match &lane.main_checkout {
            Some(main) => {
                let debugs: Vec<PathBuf> = targets
                    .iter()
                    .map(|target| target.join(DEBUG_DIR))
                    .collect();
                match drop_foreign(&staging, main, &debugs) {
                    Ok(report) => Some(report),
                    Err(reason) => return (SeedOutcome::NoSource { reason }, None),
                }
            }
            None => None,
        };
        // KT-2244 — the owner's target paths name the lane's own instead.
        let relocation = match relocate_staging(&staging, &lane.cargo_target_dir) {
            Ok(report) => report,
            Err(reason) => return (SeedOutcome::NoSource { reason }, None),
        };
        // Only a clone that became the lane's was relocated for it.
        if let Err(error) = commit_into_lane(&staging, &lane.cargo_target_dir) {
            let _ = std::fs::remove_dir_all(&staging);
            return (
                SeedOutcome::Unsupported {
                    reason: format!("the clone cannot be moved into the lane: {error}"),
                },
                None,
            );
        }
        *relocated = Some(relocation);
        return (seeded, report);
    }
    let _ = std::fs::remove_dir_all(&staging);
    let outcome = match unsupported {
        Some(reason) => SeedOutcome::Unsupported { reason },
        None => SeedOutcome::NoSource {
            reason: format!("no usable source: {}", skipped.join("; ")),
        },
    };
    (outcome, None)
}

/// Where a lane's seed is cloned and checked before it becomes the lane's: under
/// the main checkout's `target/`, beside the lane targets, no sandbox's write
/// root (a lane target is its worker's: a process left there could swap it).
fn private_staging(lane: &WorkerLane) -> Option<PathBuf> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // KT-2226 — a warm-up given up on stages nothing more.
    if warm_beacon::thread_given_up() {
        return None;
    }
    let dir = lane
        .main_checkout
        .as_ref()?
        .join("target")
        .join(".kronn-seeding");
    std::fs::create_dir_all(&dir).ok()?;
    // What a warm-up of this lane left when its process died. KT-2244 — a
    // staging of this process, or of another that is alive, may be in use (a
    // warm-up given up on still runs beside the next one): it stays.
    let own = format!("{}~", lane.name);
    for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(rest) = name.to_str().and_then(|name| name.strip_prefix(&own)) else {
            continue;
        };
        let stale = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > STAGING_MAX_AGE);
        if !stale && staging_owner_alive(rest) {
            continue;
        }
        let _ = std::fs::remove_dir_all(entry.path());
    }
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Some(dir.join(format!("{own}{}-{next}", std::process::id())))
}

/// Why [`private_staging`] gave none: a warm-up given up on meanwhile (it
/// checks that first), else no main checkout to stage in.
fn no_staging_reason() -> String {
    if warm_beacon::thread_given_up() {
        GIVEN_UP_SEEDING.into()
    } else {
        "the lane has no main checkout to stage its seed in".into()
    }
}

/// A staging older than this is swept whoever named it: its process is gone,
/// and a live one with its pid is another process (pids are reused).
const STAGING_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// Whether the process that named a staging `<pid>-<n>…` may still use it:
/// this one, or any other that is alive. A name whose pid cannot be read, or
/// names pid 0 (no process: `kill(0, …)` would test this process group), is
/// no live process's.
fn staging_owner_alive(rest: &str) -> bool {
    let Some(pid) = rest
        .split(['-', '.'])
        .next()
        .and_then(|pid| pid.parse::<u32>().ok())
    else {
        return false;
    };
    if pid == 0 {
        return false;
    }
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        // SAFETY: signal 0 only checks that the process exists.
        (unsafe { libc::kill(pid, 0) }) == 0
            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Move the checked `staging` in as the lane's `debug/` by one rename relative to
/// the lane target, opened without following a link: a lane target a process
/// swapped for a link is never written through.
///
/// KT-2226 — refused on a warm-up thread that was given up on (the worker went
/// on cold, or the execution was parked): a clone that returns that late leaves
/// the lane alone, which the worker or a resumed warm-up may be using by now.
fn commit_into_lane(staging: &Path, lane_target: &Path) -> io::Result<()> {
    if warm_beacon::thread_given_up() {
        return Err(io::Error::other(
            "the warm-up was given up on while the seed was cloned",
        ));
    }
    rename_into_lane(staging, lane_target)
}

#[cfg(unix)]
fn rename_into_lane(staging: &Path, lane_target: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::create_dir_all(lane_target)?;
    let dir = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(lane_target)?;
    let from = std::ffi::CString::new(staging.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains a NUL byte"))?;
    let to = std::ffi::CString::new(DEBUG_DIR).map_err(io::Error::other)?;
    // SAFETY: both names are NUL-terminated strings and `dir` an open directory.
    let status =
        unsafe { libc::renameat(libc::AT_FDCWD, from.as_ptr(), dir.as_raw_fd(), to.as_ptr()) };
    if status == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(not(unix))]
fn rename_into_lane(staging: &Path, lane_target: &Path) -> io::Result<()> {
    std::fs::create_dir_all(lane_target)?;
    std::fs::rename(staging, lane_target.join(DEBUG_DIR))
}

// ─── Warm start ───────────────────────────────────────────────────────────

/// Writes the lane's marker: `lock_hash` is the aggregate key (what a marker
/// always carried), `roots` what each root did.
fn write_marker(
    lane: &WorkerLane,
    lock_hash: &str,
    home: &HomeKey,
    roots: Vec<RootMark>,
) -> io::Result<()> {
    let marker = WarmMarker {
        lock_hash: lock_hash.to_string(),
        cargo_home: home.cargo_home.clone(),
        roots,
        completed_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0),
    };
    let bytes = serde_json::to_vec(&marker).map_err(io::Error::other)?;
    // KT-2131 — a link the worker planted at the old fixed staging name goes as
    // an entry; the marker is a fresh file renamed into the lane target.
    #[cfg(unix)]
    if let Ok(Some(dir)) = lane.open_in_write_root(&lane.cargo_target_dir, false) {
        let _ = dir.unlink_file(std::ffi::OsStr::new(&format!("{WARM_MARKER}.tmp")));
    }
    lane.write_in_write_root(&lane.cargo_target_dir, WARM_MARKER, &bytes)
}

/// What a warm-up needs besides the lane itself: the project's settings, the way
/// to ask Cargo where a crate builds, and the runner of the seed's own build.
/// Everything here is injectable, so the warm-up is testable without Cargo.
pub struct WarmHost<'a> {
    /// Build each Rust root's seed with `compiler_env` before cloning it.
    pub seed_alignment: bool,
    /// The lane's C compiler environment (the owner's settings, or detected).
    pub compiler_env: Vec<(String, String)>,
    /// A shell command that replaces the detected first build. It runs only
    /// under the lane's OS sandbox ([`ProbeRunner::confined`]): the worktree it
    /// runs in holds files the worker wrote.
    pub first_build_command: Option<String>,
    /// The Rust roots to warm (relative directories); `None` = every detected one.
    pub rust_roots: Option<Vec<String>>,
    /// Resolves a crate directory of the MAIN checkout to its target directory.
    pub metadata: project_toolchains::MetadataResolver<'a>,
    /// Runs the seed's alignment build. The seed is the owner's own target,
    /// which no worker's sandbox may write: this runner must not be confined.
    pub seed_runner: &'a dyn ProbeRunner,
    /// How long that build waits for Cargo's lock on the seed.
    pub lock_wait: Duration,
    /// KT-1727 — what the execution's validations build; `None` when they
    /// could not be read (the detected roots are warmed, as before).
    pub plan: Option<WarmPlan>,
    /// KT-1727 — the integration branch whose Kronn-built seed this lane may clone.
    pub integration_seed: Option<IntegrationSeedHost<'a>>,
}

/// KT-1727 — where a lane's integration seed is and how it is built.
pub struct IntegrationSeedHost<'a> {
    /// The main checkout.
    pub repo: PathBuf,
    pub branch: String,
    /// Runs the seed's builds under the lane sandbox profile (integrated code
    /// is worker-written), and its lock-only dependency fetch.
    pub runner: &'a SeedRunner,
    pub fetch: Option<SeedFetch>,
}

#[derive(Debug, Clone, Copy)]
enum SlotFailure {
    Cancelled,
    TimedOut,
}

/// The lane's place in the host's build gate, taken at most once and only when
/// something is about to build (the seed's alignment, or the first build).
struct Slot<'a, F: FnOnce(usize)> {
    cwd: &'a Path,
    gate: &'a BuildGate,
    limit: usize,
    /// KT-2260 — the wait's own bound, not the first build's.
    max_wait: Duration,
    /// What `max_wait` exceeds the warm-up's bound by (the beacon allows it).
    beyond: Duration,
    cancel: &'a CancellationToken,
    on_wait: Option<F>,
    permit: Option<BuildPermit<'a>>,
    failure: Option<SlotFailure>,
    queued_ms: u64,
    held_since: Option<Instant>,
}

impl<'a, F: FnOnce(usize)> Slot<'a, F> {
    fn take(&mut self) -> Result<(), SlotFailure> {
        if self.permit.is_some() {
            return Ok(());
        }
        if let Some(failure) = self.failure {
            return Err(failure);
        }
        // KT-2226 — the beacon says the warm-up queues; the caller marks what
        // it runs once the slot is its own.
        warm_beacon::mark_beyond(WarmingStepKind::GateWait, self.beyond);
        let queued = Instant::now();
        let mut waited = false;
        let on_wait = self.on_wait.take();
        let acquired =
            self.gate
                .acquire_within(self.cwd, self.limit, self.max_wait, self.cancel, |ahead| {
                    waited = true;
                    if let Some(on_wait) = on_wait {
                        on_wait(ahead);
                    }
                });
        let waited_ms = queued.elapsed().as_millis() as u64;
        match acquired {
            GateWait::Acquired(permit) => {
                self.permit = Some(permit);
                self.held_since = Some(Instant::now());
                self.queued_ms = if waited { waited_ms } else { 0 };
                Ok(())
            }
            GateWait::Cancelled => {
                self.queued_ms = waited_ms;
                self.failure = Some(SlotFailure::Cancelled);
                Err(SlotFailure::Cancelled)
            }
            GateWait::TimedOut => {
                self.queued_ms = waited_ms;
                self.failure = Some(SlotFailure::TimedOut);
                Err(SlotFailure::TimedOut)
            }
        }
    }

    /// KT-2260 — the outcome of a lane whose wait for its slot ran out.
    fn exceeded(&self) -> FirstBuild {
        FirstBuild::WaitExceeded {
            waited_ms: self.queued_ms,
            detail: format!(
                "{WAIT_EXCEEDED} after {} (its bound: {}): the lane was not built",
                minutes(Duration::from_millis(self.queued_ms)),
                minutes(self.max_wait)
            ),
        }
    }
}

/// A wait as a principal reads it: whole minutes, rounded up.
fn minutes(wait: Duration) -> String {
    format!("{} min", wait.as_secs().div_ceil(60))
}

/// KT-2260 — how long a lane may queue for a build slot: behind a seed build
/// (the seed's own bound), then behind one first build, plus what the slot's
/// holder does outside both bounds (the seed's checkout and freeze, a clone).
fn slot_wait(settings: &WarmStartSettings, seed_bound: Duration) -> Duration {
    seed_bound
        .saturating_add(settings.first_build_timeout)
        .saturating_add(warm_beacon::WARM_STALL_GRACE)
}

/// Tests pin the slot wait of the lanes of a main checkout (canonical path).
#[cfg(any(test, feature = "test-support"))]
pub fn test_slot_waits() -> &'static Mutex<std::collections::HashMap<PathBuf, Duration>> {
    static WAITS: OnceLock<Mutex<std::collections::HashMap<PathBuf, Duration>>> = OnceLock::new();
    WAITS.get_or_init(Default::default)
}

#[cfg(any(test, feature = "test-support"))]
fn pinned_slot_wait(lane: &WorkerLane) -> Option<Duration> {
    let main = lane.main_checkout.as_ref()?.canonicalize().ok()?;
    test_slot_waits()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(&main)
        .copied()
}

/// One Rust root of the worktree while it is warmed.
struct CrateState {
    root: RustRoot,
    seed_target: Option<PathBuf>,
    /// Why the root has no seed target (Cargo could not say where it builds).
    unresolved: Option<String>,
    alignment: SeedAlignment,
}

impl CrateState {
    fn new(root: &RustRoot, reason: &str) -> Self {
        Self {
            root: root.clone(),
            seed_target: None,
            unresolved: None,
            alignment: SeedAlignment::skipped(reason),
        }
    }

    fn warmed(&self, build: FirstBuild) -> WarmedCrate {
        WarmedCrate {
            path: self.root.label(),
            seed_target: self.seed_target.clone(),
            seed_aligned: self.alignment.clone(),
            build,
        }
    }
}

/// The marker's key: the roots' lock hash; with a declared first-build command,
/// a hash over the command and the locks, so changing either re-warms the lane.
fn warm_key(roots: &[RustRoot], command: Option<&str>) -> Option<String> {
    let locks = project_toolchains::combined_lock_hash(roots);
    match command {
        None => locks,
        Some(command) => Some(project_toolchains::text_hash(&format!(
            "{command}\n{}",
            locks.unwrap_or_default()
        ))),
    }
}

/// One thing the warm-up builds, and the key its outcome is remembered under: a
/// Rust root, or the project's declared command.
#[derive(Debug, Clone)]
struct Unit {
    label: String,
    key: String,
}

/// The units of a warm-up, in the order of `roots` (or the single command unit
/// when a command replaces the roots' builds).
fn warm_units(
    roots: &[RustRoot],
    command: Option<&str>,
    aggregate: Option<&str>,
    compiler_env: &[(String, String)],
    plan: Option<&WarmPlan>,
) -> Vec<Unit> {
    if command.is_some() {
        return vec![Unit {
            label: "command".into(),
            key: task_worker_root_marks::root_key("command", aggregate, compiler_env),
        }];
    }
    roots
        .iter()
        .map(|root| Unit {
            label: root.label(),
            key: task_worker_root_marks::root_key(
                &root.label(),
                planned_lock(root, plan).as_deref(),
                compiler_env,
            ),
        })
        .collect()
}

/// KT-1727 — a root's lock hash, folded with the builds the plan runs on it:
/// other validations warm the lane again.
fn planned_lock(root: &RustRoot, plan: Option<&WarmPlan>) -> Option<String> {
    let lock = root.lock_hash();
    let label = root.label();
    let builds: Vec<&PlannedBuild> = plan
        .map(|plan| plan.builds_of(&label).collect())
        .unwrap_or_default();
    if builds.is_empty() {
        return lock;
    }
    let lock = lock?;
    let default = plan.is_some_and(|plan| plan.keeps_default(&label));
    let builds = serde_json::to_string(&(builds, default)).unwrap_or_default();
    Some(project_toolchains::text_hash(&format!("{lock}\n{builds}")))
}

/// The lane's marker, when what it vouches for is still there: a Cargo lane
/// needs its `debug/`.
fn usable_marker(lane: &WorkerLane, no_cargo_roots: bool) -> Option<WarmMarker> {
    if !no_cargo_roots && !lane.cargo_target_dir.join(DEBUG_DIR).is_dir() {
        return None;
    }
    read_marker(&lane.cargo_target_dir)
}

/// What the lane's marker says `unit` did, for its key. A marker written before
/// per-root entries (none) vouches for the whole lane at its aggregate key.
fn marked(marker: Option<&WarmMarker>, unit: &Unit, aggregate: Option<&str>) -> Option<RootState> {
    let marker = marker?;
    if marker.roots.is_empty() {
        return (Some(marker.lock_hash.as_str()) == aggregate).then_some(RootState::Built);
    }
    marker
        .roots
        .iter()
        .find(|mark| mark.path == unit.label && mark.key == unit.key)
        .map(|mark| mark.state.clone())
}

/// The environment of a lane's own builds: the lane's, with the compiler
/// environment the seed was aligned to, so the two agree by construction.
fn lane_build_env(
    lane: &WorkerLane,
    provisioned: &Provisioned,
    host: &WarmHost<'_>,
) -> Vec<(String, OsString)> {
    let mut env: Vec<(String, OsString)> = lane
        .env(provisioned)
        .into_iter()
        .filter(|(name, _)| {
            !host
                .compiler_env
                .iter()
                .any(|(own, _)| own.as_str() == *name)
        })
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    env.extend(
        host.compiler_env
            .iter()
            .map(|(name, value)| (name.clone(), OsString::from(value))),
    );
    env
}

/// The environment of a seed's alignment build: what changes a build script's
/// fingerprint (the compiler environment, the Cargo home) and what keeps it
/// offline and as light as a lane's, aimed at the seed's own target. Nothing of
/// the lane's ports, data directory or tooling.
fn seed_build_env(
    lane: &WorkerLane,
    provisioned: &Provisioned,
    host: &WarmHost<'_>,
    target: &Path,
) -> Vec<(String, OsString)> {
    const KEPT: [&str; 3] = ["CARGO_HOME", "CARGO_NET_OFFLINE", CARGO_BUILD_JOBS_NAME];
    let mut env: Vec<(String, OsString)> = lane
        .env(provisioned)
        .into_iter()
        .filter(|(name, _)| KEPT.contains(name))
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    env.extend(
        host.compiler_env
            .iter()
            .map(|(name, value)| (name.clone(), OsString::from(value))),
    );
    env.push((
        "CARGO_TARGET_DIR".to_string(),
        target.as_os_str().to_os_string(),
    ));
    env
}

const CARGO_BUILD_JOBS_NAME: &str = "CARGO_BUILD_JOBS";

#[allow(clippy::too_many_arguments)]
fn record_of(
    lock_hash: Option<String>,
    seed: SeedOutcome,
    jobs: u32,
    first_build: FirstBuild,
    queued_ms: u64,
    seed_ms: Option<u64>,
    crates: Vec<WarmedCrate>,
) -> WarmStartRecord {
    WarmStartRecord {
        lock_hash,
        seed,
        build_jobs: jobs,
        first_build,
        queued_ms,
        provision_ms: None,
        seed_ms,
        crates,
        skipped_by_validations: None,
        warm_plan: None,
        integration_seed: None,
        seed_portability: None,
        relocation: None,
        relocation_status: None,
    }
}

fn classify(
    outcome: crate::core::task_worker_env::ProbeOutcome,
    started: Instant,
    cancel: &CancellationToken,
) -> FirstBuild {
    let duration_ms = started.elapsed().as_millis() as u64;
    if !outcome.success && cancel.is_cancelled() {
        FirstBuild::Cancelled { duration_ms }
    } else if outcome.success {
        FirstBuild::Succeeded { duration_ms }
    } else if outcome.detail.starts_with(TIMED_OUT_DETAIL_PREFIX) {
        FirstBuild::TimedOut { duration_ms }
    } else {
        FirstBuild::Failed {
            duration_ms,
            detail: outcome.detail,
        }
    }
}

/// Seed the lane target, then run its first build under the host gate.
///
/// `on_wait` is called once, with the number of builds ahead, when the gate is
/// full — before blocking. A build that fails or times out is recorded and
/// leaves no marker; the worker is launched regardless.
#[allow(clippy::too_many_arguments)]
pub fn warm_lane(
    lane: &WorkerLane,
    provisioned: &Provisioned,
    settings: &WarmStartSettings,
    host: &WarmHost<'_>,
    gate: &BuildGate,
    runner: &dyn ProbeRunner,
    clone: CloneTree<'_>,
    on_wait: impl FnOnce(usize),
) -> WarmStartRecord {
    warm_lane_cancellable(
        lane,
        provisioned,
        settings,
        host,
        gate,
        runner,
        clone,
        &CancellationToken::new(),
        on_wait,
    )
}

/// [`warm_lane`] that stops when `cancel` fires: a queued first build leaves
/// the gate without taking a slot, a running one is killed (the runner owns
/// that) and its slot is freed. Nothing is marked warm.
///
/// The steps, for a repository that is not Kronn's: every Rust workspace root
/// found from the manifests is a unit of warm-up (`cargo metadata` says where its
/// seed is); its seed is built once with the lane's compiler environment when it
/// was not ([`task_worker_seed_align`]); the lane is cloned from the seeds; each
/// root is built (or the project's declared command is run), under one time
/// bound. A project with no Rust root and no declared command is not warmed, and
/// the record says why.
#[allow(clippy::too_many_arguments)]
pub(crate) fn warm_lane_cancellable(
    lane: &WorkerLane,
    provisioned: &Provisioned,
    settings: &WarmStartSettings,
    host: &WarmHost<'_>,
    gate: &BuildGate,
    runner: &dyn ProbeRunner,
    clone: CloneTree<'_>,
    cancel: &CancellationToken,
    on_wait: impl FnOnce(usize),
) -> WarmStartRecord {
    let mut extras = WarmExtras::default();
    let mut record = warm_lane_inner(
        lane,
        provisioned,
        settings,
        host,
        gate,
        runner,
        clone,
        cancel,
        on_wait,
        &mut extras,
    );
    // Only a plan the warm-up followed: the owner's roots or command override it.
    record.warm_plan = host
        .plan
        .clone()
        .filter(|_| host.rust_roots.is_none() && host.first_build_command.is_none());
    record.integration_seed = extras.integration_seed;
    record.seed_portability = extras.portability;
    if let Some((report, status)) = extras.relocation {
        record.relocation = Some(report);
        record.relocation_status = Some(status);
    }
    record
}

/// What [`warm_lane_inner`] learns besides its record (KT-1727).
#[derive(Default)]
struct WarmExtras {
    integration_seed: Option<IntegrationSeedUse>,
    portability: Option<SeedPortability>,
    /// KT-2244 — what relocating the lane target's outputs did, and came to.
    relocation: Option<(RelocationReport, WarmingRelocationStatus)>,
    /// When this warm-up's own seed refresh ended.
    refreshed_at: Option<Instant>,
}

#[allow(clippy::too_many_arguments)]
fn warm_lane_inner(
    lane: &WorkerLane,
    provisioned: &Provisioned,
    settings: &WarmStartSettings,
    host: &WarmHost<'_>,
    gate: &BuildGate,
    runner: &dyn ProbeRunner,
    clone: CloneTree<'_>,
    cancel: &CancellationToken,
    on_wait: impl FnOnce(usize),
    extras: &mut WarmExtras,
) -> WarmStartRecord {
    let jobs = settings.build_jobs;
    let home = HomeKey::of(lane, provisioned);
    // KT-1727 — the validations pick the roots, unless the owner listed them or
    // declared the first build.
    let plan = host
        .plan
        .as_ref()
        .filter(|_| host.rust_roots.is_none() && host.first_build_command.is_none());
    let detected = project_toolchains::rust_roots(&lane.worktree);
    let (roots, unknown_roots) = match plan {
        Some(plan) => {
            let wanted = plan.roots();
            let kept = detected
                .into_iter()
                .filter(|root| wanted.contains(&root.label()))
                .collect();
            (kept, Vec::new())
        }
        None => project_toolchains::select_roots(detected, host.rust_roots.as_deref()),
    };
    let command = host.first_build_command.clone();
    if roots.is_empty() && command.is_none() {
        let reason = if let Some(plan) = plan {
            let notes = if plan.notes.is_empty() {
                String::new()
            } else {
                format!(" ({})", plan.notes.join("; "))
            };
            format!(
                "no validation of the execution builds a Rust root of the repository{notes}: \
                 nothing to warm"
            )
        } else if host.rust_roots.is_some() {
            format!(
                "the project's Rust roots setting names no Rust workspace of the repository \
                 ({}): nothing to warm",
                unknown_roots.join(", ")
            )
        } else {
            "no Cargo.toml in the repository and no first-build command declared for this \
             project: nothing to warm"
                .to_string()
        };
        return WarmStartRecord::not_applicable(&reason, jobs);
    }
    let cargo_lock = project_toolchains::combined_lock_hash(&roots);
    let lock_hash = warm_key(&roots, command.as_deref());
    if let Err(error) = std::fs::create_dir_all(&lane.cargo_target_dir) {
        return WarmStartRecord::not_applicable(
            &format!(
                "the lane target {} cannot be created: {error}",
                lane.cargo_target_dir.display()
            ),
            jobs,
        );
    }
    if cancel.is_cancelled() {
        return record_of(
            lock_hash,
            SeedOutcome::NotApplicable {
                reason: "cancelled before the lane was seeded".into(),
            },
            jobs,
            FirstBuild::Cancelled { duration_ms: 0 },
            0,
            None,
            Vec::new(),
        );
    }
    let seed_bound =
        host.integration_seed
            .as_ref()
            .map_or(integration_seed::DEFAULT_BUILD_BOUND, |seed| {
                integration_seed::build_bound(&integration_seed::SeedLayout::of(
                    &seed.repo,
                    &seed.branch,
                ))
            });
    let max_wait = slot_wait(settings, seed_bound);
    #[cfg(any(test, feature = "test-support"))]
    let max_wait = pinned_slot_wait(lane).unwrap_or(max_wait);
    let mut slot = Slot {
        cwd: &lane.worktree,
        gate,
        limit: settings.max_concurrent_builds,
        max_wait,
        beyond: max_wait.saturating_sub(settings.first_build_timeout),
        cancel,
        on_wait: Some(on_wait),
        permit: None,
        failure: None,
        queued_ms: 0,
        held_since: None,
    };

    let seeding = Instant::now();
    warm_beacon::mark(WarmingStepKind::SeedClone);
    // A link counts as present and is never followed: the check refuses it.
    // By path, and safe so: one read-only `lstat`, which writes nothing and
    // whose answer only chooses between checking the lane and seeding it.
    // Both reopen the lane target from its parent without following a link
    // (a check refuses a linked one; a seed commits by a rename relative to
    // its fd, refused over an existing entry).
    let lane_debug_present =
        || std::fs::symlink_metadata(lane.cargo_target_dir.join(DEBUG_DIR)).is_ok();
    let mut destination_present = lane_debug_present();
    // KT-2244 — cloned before its outputs were relocated, or from a seed whose
    // build directory went since: they may name what is gone. A `debug/` that
    // is removed for it is seeded again below, as a lane without one.
    let mut repaired: Option<PresentRepair> = None;
    if destination_present && !roots.is_empty() {
        let repair = relocate_present(lane, cancel);
        destination_present = lane_debug_present();
        extras.relocation = Some((repair.report().clone(), repair.status()));
        repaired = Some(repair);
    }
    let mut states: Vec<CrateState> = Vec::new();
    let mut seed;
    if roots.is_empty() {
        seed = SeedOutcome::NotApplicable {
            reason: "the project has no Cargo workspace: there is no target to seed".into(),
        };
    } else if destination_present {
        states.extend(
            roots
                .iter()
                .map(|root| CrateState::new(root, "the lane target already has a debug/")),
        );
        seed = match &repaired {
            Some(PresentRepair::Removed { report, .. }) => SeedOutcome::NoSource {
                reason: report.note.clone().unwrap_or_default(),
            },
            _ => SeedOutcome::AlreadyPresent,
        };
    } else if cargo_lock.is_none() {
        states.extend(roots.iter().map(|root| {
            CrateState::new(
                root,
                "the worktree has no Cargo.lock to match a warm target",
            )
        }));
        seed = SeedOutcome::NoSource {
            reason: "the worktree has no Cargo.lock to match a warm target against".into(),
        };
    } else {
        let choice = match host.integration_seed.as_ref() {
            Some(seed_host) => choose_integration_seed(
                lane,
                provisioned,
                settings,
                host,
                seed_host,
                plan,
                &home,
                &mut slot,
                cancel,
                extras,
            ),
            None => IntegrationChoice::Fallback(None),
        };
        match choice {
            IntegrationChoice::Cancelled(used) => {
                extras.integration_seed = used;
                return record_of(
                    lock_hash,
                    SeedOutcome::NotApplicable {
                        reason: "cancelled while the integration seed was refreshed".into(),
                    },
                    jobs,
                    FirstBuild::Cancelled { duration_ms: 0 },
                    slot.queued_ms,
                    Some(seeding.elapsed().as_millis() as u64),
                    Vec::new(),
                );
            }
            IntegrationChoice::WaitExceeded(used) => {
                extras.integration_seed = used;
                return record_of(
                    lock_hash,
                    SeedOutcome::NotApplicable {
                        reason: WAIT_EXCEEDED.into(),
                    },
                    jobs,
                    slot.exceeded(),
                    slot.queued_ms,
                    Some(seeding.elapsed().as_millis() as u64),
                    Vec::new(),
                );
            }
            IntegrationChoice::Use(usable, used) => {
                let alignment = match &used.refresh {
                    Some(SeedRefresh::Built {
                        build_ms, rebuilt, ..
                    }) => SeedAlignment::Aligned {
                        rebuilt: *rebuilt,
                        build_ms: *build_ms,
                    },
                    _ => SeedAlignment::Aligned {
                        rebuilt: false,
                        build_ms: 0,
                    },
                };
                extras.integration_seed = Some(used);
                states.extend(roots.iter().map(|root| CrateState {
                    root: root.clone(),
                    seed_target: Some(usable.layout.target.clone()),
                    unresolved: None,
                    alignment: alignment.clone(),
                }));
                warm_beacon::mark(WarmingStepKind::SeedClone);
                let (outcome, portability, relocated) =
                    clone_integration_seed(lane, &usable, clone, alignment, host.lock_wait, cancel);
                seed = outcome;
                extras.portability = portability;
                extras.relocation = after_removal(relocated, &repaired);
            }
            IntegrationChoice::Fallback(used) => {
                extras.integration_seed = used;
                states.extend(roots.iter().map(|root| CrateState::new(root, "")));
                // Where each root builds in the MAIN checkout: asked of Cargo there.
                for state in &mut states {
                    match lane.main_checkout.as_ref() {
                        None => {
                            state.unresolved = Some(
                                "the worktree is not a managed one: there is no main checkout"
                                    .into(),
                            );
                        }
                        Some(main) => match (host.metadata)(&state.root.in_checkout(main)) {
                            Ok(CargoMetadata {
                                target_directory, ..
                            }) => state.seed_target = Some(target_directory),
                            Err(error) => {
                                state.unresolved = Some(format!("{}: {error}", state.root.label()));
                            }
                        },
                    }
                }
                // Align every seed with the lane's compiler environment, when due.
                let skip_reason = if !host.seed_alignment {
                    Some("seed alignment is off for this project")
                } else if host.compiler_env.is_empty() {
                    Some("the lane sets no compiler environment: nothing to align")
                } else if !home.main_checkout_reusable {
                    Some("the lane does not use the host's Cargo home: the seed is not reusable")
                } else {
                    None
                };
                for state in &mut states {
                    let Some(target) = state.seed_target.clone() else {
                        let why = state
                            .unresolved
                            .clone()
                            .unwrap_or_else(|| "no seed target".into());
                        state.alignment = SeedAlignment::skipped(format!("no seed: {why}"));
                        continue;
                    };
                    if let Some(reason) = skip_reason {
                        state.alignment = SeedAlignment::skipped(reason);
                        continue;
                    }
                    let Some(main) = lane.main_checkout.as_ref() else {
                        continue;
                    };
                    let main_dir = state.root.in_checkout(main);
                    let request = AlignRequest {
                        main_crate_dir: &main_dir,
                        target: &target,
                        lock_hash: project_toolchains::file_hash(&main_dir.join("Cargo.lock")),
                        compiler_env: &host.compiler_env,
                        commands: alignment_commands(&state.root, main, plan),
                        build_env: seed_build_env(lane, provisioned, host, &target),
                        timeout: settings.first_build_timeout / 2,
                        lock_wait: host.lock_wait,
                    };
                    state.alignment = match task_worker_seed_align::assess(&request) {
                        Assessment::Settled(alignment) => alignment,
                        Assessment::NeedsBuild(stale) => match slot.take() {
                            Ok(()) => {
                                warm_beacon::mark(WarmingStepKind::SeedClone);
                                task_worker_seed_align::build_aligned(
                                    &request,
                                    &stale,
                                    host.seed_runner,
                                    cancel,
                                )
                            }
                            Err(SlotFailure::Cancelled) => {
                                return record_of(
                                    lock_hash,
                                    SeedOutcome::NotApplicable {
                                        reason: "cancelled while the seed was aligned".into(),
                                    },
                                    jobs,
                                    FirstBuild::Cancelled { duration_ms: 0 },
                                    slot.queued_ms,
                                    Some(seeding.elapsed().as_millis() as u64),
                                    Vec::new(),
                                );
                            }
                            // KT-2260 — no clone and no build for a lane whose wait ran out.
                            Err(SlotFailure::TimedOut) => {
                                return record_of(
                                    lock_hash,
                                    SeedOutcome::NotApplicable {
                                        reason: WAIT_EXCEEDED.into(),
                                    },
                                    jobs,
                                    slot.exceeded(),
                                    slot.queued_ms,
                                    Some(seeding.elapsed().as_millis() as u64),
                                    Vec::new(),
                                );
                            }
                        },
                    };
                }
                let targets: Vec<PathBuf> = states
                    .iter()
                    .filter_map(|state| state.seed_target.clone())
                    .collect();
                seed = if targets.is_empty() {
                    let unresolved: Vec<String> = states
                        .iter()
                        .filter_map(|state| state.unresolved.clone())
                        .collect();
                    SeedOutcome::NoSource {
                        reason: format!(
                            "no seed target could be resolved: {}",
                            unresolved.join("; ")
                        ),
                    }
                } else {
                    warm_beacon::mark(WarmingStepKind::SeedClone);
                    let (outcome, report, relocated) = seed_lane(lane, &home, &targets, clone);
                    if let (Some(report), Some(main)) = (report, &lane.main_checkout) {
                        extras.portability = Some(SeedPortability::of(main, report, None));
                    }
                    extras.relocation = after_removal(relocated, &repaired);
                    outcome
                };
                if let SeedOutcome::Cloned {
                    source, aligned, ..
                } = &mut seed
                {
                    *aligned = states
                        .iter()
                        .find(|state| state.seed_target.as_deref() == Some(source.as_path()))
                        .map(|state| state.alignment.clone());
                }
            }
        }
    }
    let seed_ms = seeding.elapsed().as_millis() as u64;
    let unknown_crates = || -> Vec<WarmedCrate> {
        unknown_roots
            .iter()
            .map(|path| WarmedCrate {
                path: path.clone(),
                seed_target: None,
                seed_aligned: SeedAlignment::skipped("not a Rust root of the repository"),
                build: FirstBuild::Skipped {
                    reason: "listed in the project's Rust roots setting, but there is no \
                             Cargo.toml there"
                        .into(),
                },
            })
            .collect()
    };
    let skipped_crates = |states: &[CrateState], reason: &str| -> Vec<WarmedCrate> {
        let mut crates: Vec<WarmedCrate> = states
            .iter()
            .map(|state| {
                state.warmed(FirstBuild::Skipped {
                    reason: reason.to_string(),
                })
            })
            .collect();
        crates.extend(unknown_crates());
        crates
    };

    // `--locked` cannot build without a lock file, and a build with no lock hash
    // could not be marked warm: nothing to run, nothing to wait for.
    if cargo_lock.is_none() && command.is_none() {
        let reason = "the worktree has no Cargo.lock: a locked first build is not possible";
        return record_of(
            lock_hash,
            seed,
            jobs,
            FirstBuild::Skipped {
                reason: reason.into(),
            },
            0,
            Some(seed_ms),
            skipped_crates(&states, reason),
        );
    }

    // What each unit (a Rust root, or the declared command) already is. Per unit,
    // so one root's success survives another's failure: it was built or failed in
    // this lane (the lane's marker), or failed before for this very key in another
    // lane of the project (the failure cache beside the seed). Neither is run again.
    let units = warm_units(
        &roots,
        command.as_deref(),
        lock_hash.as_deref(),
        &host.compiler_env,
        plan,
    );
    let marker = usable_marker(lane, roots.is_empty());
    let mut marks: Vec<RootMark> = marker
        .as_ref()
        .map(|marker| marker.roots.clone())
        .unwrap_or_default();
    let mut marks_changed = false;
    let mut known: Vec<Option<WarmedCrate>> = vec![None; states.len()];
    let mut pending: Vec<usize> = Vec::new();
    let mut command_pending = false;
    let mut failed_before = 0usize;
    let mut not_warmable = 0usize;
    if command.is_some() {
        match marked(marker.as_ref(), &units[0], lock_hash.as_deref()) {
            None => command_pending = true,
            Some(RootState::Built) => {}
            Some(RootState::Failed { .. }) => failed_before += 1,
        }
    } else {
        for (index, state) in states.iter().enumerate() {
            let unit = &units[index];
            let prior = marked(marker.as_ref(), unit, lock_hash.as_deref()).or_else(|| {
                let seed = state.seed_target.as_deref()?;
                let reason = task_worker_root_marks::cached_failure(seed, &unit.label, &unit.key)?;
                task_worker_root_marks::upsert(
                    &mut marks,
                    RootMark::new(
                        &unit.label,
                        &unit.key,
                        RootState::Failed {
                            reason: reason.clone(),
                        },
                    ),
                );
                marks_changed = true;
                Some(RootState::Failed { reason })
            });
            match prior {
                // KT-2034 — never run, never marked: the input may exist next time.
                None => match state.root.missing_compile_input() {
                    Some(reason) => {
                        not_warmable += 1;
                        known[index] = Some(state.warmed(FirstBuild::NotWarmable { reason }));
                    }
                    None => pending.push(index),
                },
                Some(RootState::Built) => {
                    known[index] = Some(state.warmed(FirstBuild::Skipped {
                        reason: ALREADY_BUILT_REASON.into(),
                    }));
                }
                Some(RootState::Failed { reason }) => {
                    failed_before += 1;
                    known[index] = Some(state.warmed(FirstBuild::Failed {
                        duration_ms: 0,
                        detail: format!(
                            "not retried: it failed before for this Cargo.lock and compiler \
                             environment: {reason}"
                        ),
                    }));
                }
            }
        }
    }
    if pending.is_empty() && !command_pending {
        if marks_changed {
            if let Err(error) = write_marker(lane, lock_hash.as_deref().unwrap_or(""), &home, marks)
            {
                tracing::warn!(lane = %lane.name, "warm marker not written: {error}");
            }
        }
        let reason = if failed_before == 0 && not_warmable == 0 {
            "the lane target was already built for this Cargo.lock".to_string()
        } else {
            let mut why = Vec::new();
            if failed_before > 0 {
                why.push(format!(
                    "{failed_before} root(s) failed before for this Cargo.lock and compiler \
                     environment and are not retried"
                ));
            }
            if not_warmable > 0 {
                why.push(format!("{not_warmable} root(s) cannot compile in a lane"));
            }
            format!("nothing left to build: {}", why.join("; "))
        };
        let mut crates: Vec<WarmedCrate> = known.into_iter().flatten().collect();
        if command.is_some() {
            crates = skipped_crates(
                &states,
                "replaced by the project's declared first-build command",
            );
            crates.push(WarmedCrate {
                path: "command".into(),
                seed_target: None,
                seed_aligned: SeedAlignment::skipped("a declared command builds no seed"),
                build: FirstBuild::Skipped {
                    reason: reason.clone(),
                },
            });
        } else {
            crates.extend(unknown_crates());
        }
        return record_of(
            lock_hash,
            seed,
            jobs,
            FirstBuild::Skipped { reason },
            0,
            Some(seed_ms),
            crates,
        );
    }

    // The declared command runs the worktree's own scripts (package.json, a
    // Makefile, composer scripts), and a resumed lane's worktree holds what the
    // worker wrote: never with the host's rights. A runner that does not confine
    // its commands to the lane's OS sandbox refuses it, and the record says so.
    if command_pending && !runner.confined() {
        let detail = "the declared first-build command was not run: it executes scripts of \
                      the worktree, which the worker writes, so it only runs under the lane's \
                      OS sandbox, and this runner does not confine its commands";
        return record_of(
            lock_hash,
            seed,
            jobs,
            FirstBuild::Failed {
                duration_ms: 0,
                detail: detail.into(),
            },
            0,
            Some(seed_ms),
            {
                let mut crates = skipped_crates(
                    &states,
                    "replaced by the project's declared first-build command",
                );
                crates.push(WarmedCrate {
                    path: "command".into(),
                    seed_target: None,
                    seed_aligned: SeedAlignment::skipped("a declared command builds no seed"),
                    build: FirstBuild::Failed {
                        duration_ms: 0,
                        detail: detail.into(),
                    },
                });
                crates
            },
        );
    }

    if let Err(failure) = slot.take() {
        return match failure {
            SlotFailure::Cancelled => record_of(
                lock_hash,
                seed,
                jobs,
                FirstBuild::Cancelled { duration_ms: 0 },
                slot.queued_ms,
                Some(seed_ms),
                Vec::new(),
            ),
            // KT-2260 — a queue that did not drain within the wait's own bound
            // fails the lane with that reason: its worker is not started cold.
            SlotFailure::TimedOut => record_of(
                lock_hash,
                seed,
                jobs,
                slot.exceeded(),
                slot.queued_ms,
                Some(seed_ms),
                skipped_crates(&states, WAIT_EXCEEDED),
            ),
        };
    }
    let queued_ms = slot.queued_ms;
    warm_beacon::mark(WarmingStepKind::FirstBuild);
    // A seed refresh run by this warm-up has its own bound: the first build's starts after it.
    let deadline = extras
        .refreshed_at
        .or(slot.held_since)
        .unwrap_or_else(Instant::now)
        + settings.first_build_timeout;
    let env = lane_build_env(lane, provisioned, host);

    // What to run: the declared command, or one `cargo test` per pending Rust root.
    let mut attempted: Vec<(String, FirstBuild)> = Vec::new();
    let run = |probe: ProbeCommand| -> FirstBuild {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let started = Instant::now();
        if remaining.is_zero() {
            FirstBuild::TimedOut { duration_ms: 0 }
        } else {
            let outcome = runner.run_cancellable(
                &ProbeCommand {
                    timeout: remaining,
                    ..probe
                },
                cancel,
            );
            classify(outcome, started, cancel)
        }
    };
    let stops = |build: &FirstBuild| {
        matches!(
            build,
            FirstBuild::TimedOut { .. } | FirstBuild::Cancelled { .. }
        )
    };
    if let Some(command) = &command {
        let (program, args) = shell_for(command);
        let probe = ProbeCommand {
            program,
            args,
            cwd: lane.worktree.clone(),
            env: env.clone(),
            timeout: settings.first_build_timeout,
            priority: Priority::Background,
            clean_env: false,
        };
        attempted.push(("command".to_string(), run(probe)));
    } else {
        for &index in &pending {
            let state = &states[index];
            let label = state.root.label();
            let mut total_ms = 0;
            let mut build = FirstBuild::Succeeded { duration_ms: 0 };
            for (cwd, args) in first_build_commands(lane, &state.root, plan) {
                let probe = ProbeCommand {
                    program: "cargo".into(),
                    args,
                    cwd,
                    env: env.clone(),
                    timeout: settings.first_build_timeout,
                    // The lane's first build compiles the whole dependency graph.
                    priority: Priority::Background,
                    clean_env: false,
                };
                build = with_total(run(probe), &mut total_ms);
                if !matches!(build, FirstBuild::Succeeded { .. }) {
                    break;
                }
            }
            let stop = stops(&build);
            attempted.push((label, build));
            if stop {
                break;
            }
        }
    }
    drop(slot);

    // What each attempted unit taught: a success is marked built (and forgets an
    // old failure); a failure is marked and cached for its key; a timeout and a
    // cancellation say nothing about the root and leave no trace.
    let mut warmed: Vec<WarmedCrate> = Vec::new();
    for (label, build) in &attempted {
        let unit = units.iter().find(|unit| &unit.label == label);
        let seed_dir = states
            .iter()
            .find(|state| &state.root.label() == label)
            .and_then(|state| state.seed_target.clone());
        let learned = match build {
            FirstBuild::Succeeded { .. } => Some(RootState::Built),
            // A build that never started (no sandbox on this host, no `cargo`)
            // says nothing about the root: it is tried again once that is fixed.
            FirstBuild::Failed { detail, .. }
                if !NOT_STARTED_PREFIXES.iter().any(|p| detail.starts_with(p)) =>
            {
                Some(RootState::Failed {
                    reason: detail.clone(),
                })
            }
            _ => None,
        };
        if let (Some(unit), Some(state)) = (unit, learned) {
            match (&state, &seed_dir) {
                (RootState::Failed { reason }, Some(seed)) => {
                    task_worker_root_marks::remember_failure(seed, label, &unit.key, reason);
                }
                (RootState::Built, Some(seed)) => {
                    task_worker_root_marks::forget_failure(seed, label)
                }
                _ => {}
            }
            task_worker_root_marks::upsert(&mut marks, RootMark::new(label, &unit.key, state));
            marks_changed = true;
        }
        if command.is_none() {
            if let Some(index) = states.iter().position(|state| &state.root.label() == label) {
                known[index] = Some(states[index].warmed(build.clone()));
            }
        }
    }
    if command.is_some() {
        // The declared command replaced the roots' builds; their seeds still count.
        warmed = skipped_crates(
            &states,
            "replaced by the project's declared first-build command",
        );
        for (label, build) in &attempted {
            warmed.push(WarmedCrate {
                path: label.clone(),
                seed_target: None,
                seed_aligned: SeedAlignment::skipped("a declared command builds no seed"),
                build: build.clone(),
            });
        }
    } else {
        // A root nothing attempted (the bound ran out first) is reported, not hidden.
        for (index, entry) in known.iter_mut().enumerate() {
            if entry.is_none() {
                *entry = Some(states[index].warmed(FirstBuild::Skipped {
                    reason: "not reached: the first build stopped before it".into(),
                }));
            }
        }
        warmed.extend(known.into_iter().flatten());
        warmed.extend(unknown_crates());
    }

    // The aggregate: the first attempted build that did not succeed, else the
    // total. A root that failed before and was not retried is in its own entry.
    let total_ms: u64 = attempted
        .iter()
        .map(|(_, build)| match build {
            FirstBuild::Succeeded { duration_ms }
            | FirstBuild::Failed { duration_ms, .. }
            | FirstBuild::TimedOut { duration_ms }
            | FirstBuild::Cancelled { duration_ms } => *duration_ms,
            FirstBuild::Skipped { .. }
            | FirstBuild::NotWarmable { .. }
            | FirstBuild::Stalled { .. }
            | FirstBuild::WaitExceeded { .. } => 0,
        })
        .sum();
    let first_build = attempted
        .iter()
        .find(|(_, build)| !matches!(build, FirstBuild::Succeeded { .. }))
        .map(|(label, build)| match build {
            // Which root, when the repository has several.
            FirstBuild::Failed {
                duration_ms,
                detail,
            } if roots.len() > 1 && command.is_none() => FirstBuild::Failed {
                duration_ms: *duration_ms,
                detail: format!("{label}: {detail}"),
            },
            other => other.clone(),
        })
        .unwrap_or(FirstBuild::Succeeded {
            duration_ms: total_ms,
        });
    if marks_changed {
        if let Some(hash) = &lock_hash {
            if let Err(error) = write_marker(lane, hash, &home, marks) {
                tracing::warn!(lane = %lane.name, "warm marker not written: {error}");
            }
        }
    }
    record_of(
        lock_hash,
        seed,
        jobs,
        first_build,
        queued_ms,
        Some(seed_ms),
        warmed,
    )
}

// ─── KT-1727: the integration seed ────────────────────────────────────────

/// How a lane's seed is chosen when the integration branch is known.
enum IntegrationChoice {
    Use(UsableSeed, IntegrationSeedUse),
    /// The main checkout's target is the seed, as before; why, when it was tried.
    Fallback(Option<IntegrationSeedUse>),
    Cancelled(Option<IntegrationSeedUse>),
    /// KT-2260 — no build slot freed within the lane's wait bound.
    WaitExceeded(Option<IntegrationSeedUse>),
}

/// The integration seed of the lane's branch when it is usable for this lane,
/// refreshed first (in the lane's build slot) when the lane is at the branch tip
/// and the seed is not.
#[allow(clippy::too_many_arguments)]
fn choose_integration_seed<F: FnOnce(usize)>(
    lane: &WorkerLane,
    provisioned: &Provisioned,
    settings: &WarmStartSettings,
    host: &WarmHost<'_>,
    seed_host: &IntegrationSeedHost<'_>,
    plan: Option<&WarmPlan>,
    home: &HomeKey,
    slot: &mut Slot<'_, F>,
    cancel: &CancellationToken,
    extras: &mut WarmExtras,
) -> IntegrationChoice {
    let branch = seed_host.branch.clone();
    let not_used = |detail: String, refresh: Option<SeedRefresh>| IntegrationSeedUse {
        branch: branch.clone(),
        used: false,
        detail,
        refresh,
    };
    let fallback =
        |detail: String, refresh| IntegrationChoice::Fallback(Some(not_used(detail, refresh)));
    let Some(plan) = plan.filter(|plan| !plan.builds.is_empty()) else {
        return fallback(
            "the validations name no cargo build the seed can reproduce: the main \
             checkout's target is the seed"
                .into(),
            None,
        );
    };
    if !home.main_checkout_reusable {
        return fallback(
            "the lane does not use the host's Cargo home: no shared seed is reusable".into(),
            None,
        );
    }
    let key = integration_seed::seed_key(&plan.builds, &host.compiler_env);
    let head = match integration_seed::head_of(&lane.worktree) {
        Ok(head) => head,
        Err(error) => return fallback(error, None),
    };
    let why = match integration_seed::usable(&seed_host.repo, &branch, &head, &key) {
        Ok(usable) => {
            let detail = format!("cloned from the integration seed of {branch} at {head}");
            return IntegrationChoice::Use(
                usable,
                IntegrationSeedUse {
                    branch: branch.clone(),
                    used: true,
                    detail,
                    refresh: None,
                },
            );
        }
        Err(why) => why,
    };
    // Only a lane at the branch tip may have the seed rebuilt for it.
    if integration_seed::branch_tip(&seed_host.repo, &branch).as_deref() != Ok(head.as_str()) {
        return fallback(
            format!("{why}; the lane is not at the tip of {branch}, so no seed is built for it"),
            None,
        );
    }
    // KT-2260 — the seed's own bound (its measured build), not the lane's first build's.
    let seed_bound =
        integration_seed::build_bound(&integration_seed::SeedLayout::of(&seed_host.repo, &branch));
    match slot.take() {
        Ok(()) => warm_beacon::mark_beyond(
            WarmingStepKind::SeedClone,
            seed_bound.saturating_sub(settings.first_build_timeout),
        ),
        Err(SlotFailure::Cancelled) => {
            return IntegrationChoice::Cancelled(Some(not_used(why, None)))
        }
        Err(SlotFailure::TimedOut) => {
            return IntegrationChoice::WaitExceeded(Some(not_used(why, None)))
        }
    }
    let bootstrap = lane.main_checkout.as_ref().and_then(|main| {
        let first = plan.roots().into_iter().next()?;
        let target = (host.metadata)(&bootstrap_dir(main, &first)?)
            .ok()?
            .target_directory;
        Some((target, main.clone()))
    });
    // The lane is at the tip: its own tree gave these, as the tip's would.
    let inputs = SeedInputs {
        builds: plan.builds.clone(),
        compiler_env: host.compiler_env.clone(),
        build_env: seed_build_env(lane, provisioned, host, &lane.cargo_target_dir),
        bootstrap,
    };
    let request = RefreshRequest {
        repo: &seed_host.repo,
        branch: &branch,
        inputs: &|_| Some(inputs.clone()),
        timeout: seed_bound,
        // A refresh in progress is not waited out: the lane seeds as before.
        lock_wait: integration_seed::BRIEF_LOCK_WAIT,
        fetch: seed_host.fetch.clone(),
    };
    let refresh = integration_seed::refresh(&request, seed_host.runner, cancel);
    extras.refreshed_at = Some(Instant::now());
    if cancel.is_cancelled() {
        return IntegrationChoice::Cancelled(Some(not_used(why, Some(refresh))));
    }
    match integration_seed::usable(&seed_host.repo, &branch, &head, &key) {
        Ok(usable) => IntegrationChoice::Use(
            usable,
            IntegrationSeedUse {
                branch: branch.clone(),
                used: true,
                detail: format!("{why}: refreshed for this lane, then cloned"),
                refresh: Some(refresh),
            },
        ),
        Err(still) => fallback(
            format!("{why}; the refresh left it unusable: {still}"),
            Some(refresh),
        ),
    }
}

/// Above this many untracked files a lane is not dated file by file: it starts cold.
const MAX_LANE_ONLY_FILES: usize = 100_000;

/// Clone the integration seed into a private staging directory under the seed's
/// shared lock, check that copy (no link, the units that name the seed checkout
/// dropped), make it the lane's by one rename, then give the lane's unchanged
/// sources the seed checkout's mtimes.
fn clone_integration_seed(
    lane: &WorkerLane,
    usable: &UsableSeed,
    clone: CloneTree<'_>,
    alignment: SeedAlignment,
    lock_wait: Duration,
    cancel: &CancellationToken,
) -> (
    SeedOutcome,
    Option<SeedPortability>,
    Option<RelocationReport>,
) {
    let source = usable.layout.target.join(DEBUG_DIR);
    let no_source = |reason: String| (SeedOutcome::NoSource { reason }, None, None);
    if warm_beacon::thread_given_up() {
        return no_source(GIVEN_UP_SEEDING.into());
    }
    integration_seed::test_hook::reach("lane-before-staging");
    let Some(staging) = private_staging(lane) else {
        return no_source(no_staging_reason());
    };
    let lock = match integration_seed::lock_shared(&usable.layout, lock_wait, cancel) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            return no_source("a refresh holds the integration seed: not waited for".into())
        }
        Err(error) => {
            return no_source(format!(
                "the integration seed's lock cannot be taken: {error}"
            ))
        }
    };
    // A refresh may have started between the check and the lock.
    if !integration_seed::still_at(&usable.layout, &usable.commit) {
        return no_source("the integration seed was being refreshed: not cloned".into());
    }
    let linked = |tree: &Path| match task_worker_seed_portable::first_symlink(tree) {
        Ok(None) => None,
        Ok(Some(link)) => Some(format!("it holds a symlink ({})", link.display())),
        Err(error) => Some(format!("it cannot be checked ({error})")),
    };
    let mut refused = linked(&usable.layout.target);
    let mut clone_ms = 0;
    if refused.is_none() {
        let started = Instant::now();
        let cloned = clone(&source, &staging);
        clone_ms = started.elapsed().as_millis() as u64;
        if let Err(error) = cloned {
            drop(lock);
            let _ = std::fs::remove_dir_all(&staging);
            return (
                SeedOutcome::Unsupported {
                    reason: format!("cannot clone {}: {error}", usable.layout.target.display()),
                },
                None,
                None,
            );
        }
        integration_seed::test_hook::reach("lane-seed-cloned");
        // What the lane gets is checked, not only what it was cloned from.
        refused = linked(&staging);
    }
    drop(lock);
    if let Some(what) = refused {
        let _ = std::fs::remove_dir_all(&staging);
        integration_seed::discard(&usable.layout);
        return no_source(format!(
            "the integration seed is not cloned: {what}; it is dropped"
        ));
    }
    let report = match drop_foreign(&staging, &usable.layout.checkout, &[source]) {
        Ok(report) => report,
        Err(reason) => return no_source(reason),
    };
    // KT-2244 — what names the seed's target, a build directory of the seed
    // (gone since, or linked back by hand) or the owner's target it was
    // bootstrapped from names the lane's own target instead.
    let relocation = match relocate_staging(&staging, &lane.cargo_target_dir) {
        Ok(relocation) => relocation,
        Err(reason) => return no_source(reason),
    };
    // What only the lane holds (its lane seeds, generated assets) was never in the
    // seed: made newer than every seed unit, a unit that reads it rebuilds.
    let Some(lane_only) = integration_seed::untracked_files(&lane.worktree, MAX_LANE_ONLY_FILES)
    else {
        let _ = std::fs::remove_dir_all(&staging);
        return no_source(
            "the lane's untracked files could not be listed (or are too many to date): the \
             lane starts cold"
                .into(),
        );
    };
    if let Err(error) = commit_into_lane(&staging, &lane.cargo_target_dir) {
        let _ = std::fs::remove_dir_all(&staging);
        return (
            SeedOutcome::Unsupported {
                reason: format!("the clone cannot be moved into the lane: {error}"),
            },
            None,
            None,
        );
    }
    task_worker_seed_portable::touch_files(&lane.worktree, &lane_only, SystemTime::now());
    let mtimes =
        integration_seed::clean_tracked_files(&lane.worktree, &usable.commit).map(|files| {
            task_worker_seed_portable::align_mtimes(&lane.worktree, &usable.layout.checkout, &files)
        });
    (
        SeedOutcome::Cloned {
            source: usable.layout.target.clone(),
            kind: SeedSourceKind::IntegrationSeed,
            clone_ms,
            pruned: None,
            aligned: Some(alignment),
        },
        Some(SeedPortability::of(&usable.layout.checkout, report, mtimes)),
        Some(relocation),
    )
}

/// KT-2244 — make a private clone (`staging`, a `debug/`) name the lane target
/// wherever it names another target. Not synced: a crash throws it away. A
/// clone that cannot be relocated is removed, never kept.
fn relocate_staging(staging: &Path, lane_target: &Path) -> Result<RelocationReport, String> {
    relocation::relocate(staging, lane_target, Durability::Throwaway).map_err(|error| {
        let _ = std::fs::remove_dir_all(staging);
        format!(
            "the clone's build outputs could not be relocated to the lane ({error}): removed, \
             the lane starts cold"
        )
    })
}

/// KT-2244 — what checking a lane target that already has a `debug/` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresentRepair {
    /// Its outputs name only the lane target, or were relocated to it.
    Repaired(RelocationReport),
    /// Not checked: the report's `reason` and `note` say why.
    NotChecked(RelocationReport),
    /// Found naming another target, or stopped while checking, and left to
    /// the next warm-up: the report is the survey's when nothing was changed,
    /// or what a relocation stopped part-way did (the files it rewrote and the
    /// units it dropped stay so), with why.
    LeftAsIs(RelocationReport),
    /// Its outputs named another target and could not be relocated: its
    /// `debug/` was removed (`removed`) or, when even that failed, its warm
    /// marker, so a first build runs. The report is the survey's, with why.
    Removed {
        report: RelocationReport,
        removed: bool,
    },
}

impl PresentRepair {
    pub fn report(&self) -> &RelocationReport {
        match self {
            Self::Repaired(report) | Self::NotChecked(report) | Self::LeftAsIs(report) => report,
            Self::Removed { report, .. } => report,
        }
    }

    /// What the check came to, for the warm-up's steps and the card.
    pub fn status(&self) -> WarmingRelocationStatus {
        match self {
            Self::Repaired(report) => clone_status(report),
            Self::NotChecked(_) => WarmingRelocationStatus::NotChecked,
            Self::LeftAsIs(_) => WarmingRelocationStatus::LeftAsIs,
            Self::Removed { removed: true, .. } => WarmingRelocationStatus::Removed,
            Self::Removed { removed: false, .. } => WarmingRelocationStatus::Invalidated,
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Test builds only: the bounds of a lane's check, smaller than a seed's.
    pub(crate) static CHECK_LIMITS: std::cell::Cell<Option<relocation::Limits>> =
        const { std::cell::Cell::new(None) };
}

/// The bounds of one lane's check.
fn check_limits() -> relocation::Limits {
    #[cfg(test)]
    if let Some(limits) = CHECK_LIMITS.with(std::cell::Cell::get) {
        return limits;
    }
    relocation::Limits::default()
}

/// What relocating outputs that were all checked came to.
fn clone_status(report: &RelocationReport) -> WarmingRelocationStatus {
    if report.is_empty() {
        WarmingRelocationStatus::NothingToDo
    } else {
        WarmingRelocationStatus::Relocated
    }
}

/// KT-2244 — a lane target that already has a `debug/` (cloned before its
/// outputs were relocated, from a seed whose build directory a refresh has
/// pruned since, or from the owner's target) may name a target that is gone.
/// Checked at warm-up only, before the worker starts: a lane seeded since the
/// fix names only its own target, so nothing a later refresh removes.
///
/// Rooted: the lane target is opened from its parent without following a
/// link (`WorkerLane::open_in_write_root`), its `debug/` relative to it with
/// `O_NOFOLLOW` and only on the same file system, every Cargo lock relative to
/// that fd; the survey, the relocation and a removal go through the same fds
/// (`integration_seed_relocate`). A lane outside the managed layout (its
/// target inside its worktree) is never touched.
///
/// Under every one of Cargo's locks (a build that holds one is not waited for:
/// the lane is not checked), the `debug/` is surveyed read only, then
/// relocated in place, each file replaced by one rename and synced: a Cargo
/// that waited on a lock wakes on the very `debug/` it locked, relocated.
///
/// Bounded: one [`relocation::Budget`] (one deadline, one count of entries and
/// bytes) for the whole check, the survey, its one retry (only after an error
/// that may pass: `EINTR`, `EAGAIN`, a file gone meanwhile), the relocation and
/// a removal share it. A cancel or a give-up (KT-2226) is seen before the
/// survey and at every step of a walk: the lane is left as it is, or as far as
/// a relocation got. Only a `debug/` proven to name another target that cannot
/// be relocated is removed: never on a full disk or past a bound, never once
/// the warm-up is cancelled or given up on (the worker may be building in it).
fn relocate_present(lane: &WorkerLane, cancel: &CancellationToken) -> PresentRepair {
    let started = Instant::now();
    let timed = |report: RelocationReport, reason: WarmingRelocationReason, note: String| {
        RelocationReport {
            duration_ms: started.elapsed().as_millis() as u64,
            reason: Some(reason),
            note: Some(note),
            ..report
        }
    };
    let not_checked = |reason, note: String| {
        PresentRepair::NotChecked(timed(RelocationReport::default(), reason, note))
    };
    if warm_beacon::thread_given_up() {
        return not_checked(WarmingRelocationReason::GivenUp, GIVEN_UP_NOTE.into());
    }
    if cancel.is_cancelled() {
        return not_checked(WarmingRelocationReason::Cancelled, CANCELLED_NOTE.into());
    }
    if lane.main_checkout.is_none() {
        return not_checked(
            WarmingRelocationReason::OutsideLayout,
            "the lane target is inside its worktree, outside the managed layout: its outputs \
             are not checked"
                .into(),
        );
    }
    let (target, debug) = match open_lane_debug(lane) {
        Ok(opened) => opened,
        Err((reason, note)) => return not_checked(reason, note),
    };
    let locks = match CargoLocks::try_exclusive_in(&debug, true) {
        Ok(Some(locks)) => locks,
        Ok(None) => {
            return not_checked(
                WarmingRelocationReason::BuildRunning,
                "a build holds the lane target: its outputs are not checked this time".into(),
            )
        }
        Err(error) => {
            return not_checked(
                WarmingRelocationReason::Unreadable,
                format!("the lane target's Cargo locks cannot be taken ({error})"),
            )
        }
    };
    let stop = {
        let cancel = cancel.clone();
        move || {
            if cancel.is_cancelled() {
                Some(relocation::Stop::Cancelled)
            } else if warm_beacon::thread_given_up() {
                Some(relocation::Stop::GivenUp)
            } else {
                None
            }
        }
    };
    let mut budget = relocation::Budget::new(check_limits()).stopped_by(stop);
    sweep_dropped(&target, &mut budget);
    let stopped_note = |stop: relocation::Stop| match stop {
        relocation::Stop::Cancelled => (WarmingRelocationReason::Cancelled, CANCELLED_NOTE),
        relocation::Stop::GivenUp => (WarmingRelocationReason::GivenUp, GIVEN_UP_NOTE),
    };
    integration_seed::test_hook::reach("lane-survey-pass");
    let survey = match relocation::survey_with(&debug, &lane.cargo_target_dir, &mut budget) {
        Err(error) if may_pass(&error) => {
            std::thread::sleep(Duration::from_millis(200));
            integration_seed::test_hook::reach("lane-survey-pass");
            relocation::survey_with(&debug, &lane.cargo_target_dir, &mut budget)
        }
        surveyed => surveyed,
    };
    let survey = match survey {
        Ok(survey) => survey,
        Err(error) => {
            return match relocation::stopped(&error) {
                Some(stop) => {
                    let (reason, note) = stopped_note(stop);
                    PresentRepair::LeftAsIs(timed(RelocationReport::default(), reason, note.into()))
                }
                None if relocation::over_budget(&error) => not_checked(
                    WarmingRelocationReason::OverBudget,
                    format!("its build outputs could not be checked within bounds ({error})"),
                ),
                None => not_checked(
                    WarmingRelocationReason::Unreadable,
                    format!("its build outputs cannot be read ({error})"),
                ),
            }
        }
    };
    if survey.is_empty() {
        // What a relocation a crash stopped staged in the lane is no output.
        let _ = relocation::remove_bounded(&debug, relocation::STAGING_DIR, &mut budget);
        return PresentRepair::Repaired(RelocationReport {
            duration_ms: started.elapsed().as_millis() as u64,
            ..survey
        });
    }
    integration_seed::test_hook::reach("lane-relocation-locked");
    if let Err(error) = budget.clock() {
        if let Some(stop) = relocation::stopped(&error) {
            let (reason, note) = stopped_note(stop);
            return PresentRepair::LeftAsIs(timed(survey, reason, note.into()));
        }
    }
    let (reached, relocated) = relocation::relocate_with(
        &debug,
        &lane.cargo_target_dir,
        Durability::Synced,
        &mut budget,
    );
    // A relocation stopped part-way keeps what it rewrote and dropped: the
    // report says so, never that the lane is as it was.
    let partial = |reason, why: String| {
        let note = format!(
            "{why}: relocated as far as it got ({} files, {} units dropped); the next warm-up \
             checks the rest",
            reached.files, reached.dropped
        );
        PresentRepair::LeftAsIs(timed(reached.clone(), reason, note))
    };
    let outcome = match relocated {
        Ok(()) => PresentRepair::Repaired(RelocationReport {
            duration_ms: started.elapsed().as_millis() as u64,
            ..reached
        }),
        Err(error) => match relocation::stopped(&error) {
            Some(relocation::Stop::Cancelled) => partial(
                WarmingRelocationReason::Cancelled,
                "the warm-up was cancelled during the relocation".into(),
            ),
            Some(relocation::Stop::GivenUp) => partial(
                WarmingRelocationReason::GivenUp,
                "the warm-up was given up on during the relocation".into(),
            ),
            // A full disk says nothing of the lane: its warm outputs stay.
            None if relocation::out_of_space(&error) => partial(
                WarmingRelocationReason::OutOfSpace,
                format!("its build outputs cannot be relocated ({error})"),
            ),
            None if relocation::over_budget(&error) => partial(
                WarmingRelocationReason::OverBudget,
                format!("its build outputs cannot be relocated within bounds ({error})"),
            ),
            None => remove_present(
                &target,
                &debug,
                cancel,
                timed(
                    survey.clone(),
                    WarmingRelocationReason::RelocationFailed,
                    String::new(),
                ),
                &format!("its build outputs cannot be relocated ({error})"),
                &mut budget,
            ),
        },
    };
    drop(debug);
    drop(locks);
    outcome
}

/// Whether a failed survey may pass when run again: an interrupted call, or a
/// file a build removed between its listing and its open. A refusal (its
/// permissions, a link) or a bound never does.
fn may_pass(error: &io::Error) -> bool {
    if relocation::over_budget(error) || relocation::stopped(error).is_some() {
        return false;
    }
    if error.kind() == io::ErrorKind::NotFound {
        return true;
    }
    #[cfg(unix)]
    if matches!(error.raw_os_error(), Some(libc::EINTR) | Some(libc::EAGAIN)) {
        return true;
    }
    false
}

/// What a removal moves a lane's `debug/` aside as, beside it in the lane
/// target, before removing it.
const DROPPED_PREFIX: &str = "debug.kronn-dropped-";

/// Remove what earlier removals left moved aside in the lane target, within
/// the check's budget; past it the rest stays for the next warm-up.
fn sweep_dropped(target: &rooted_fd::Dir, budget: &mut relocation::Budget) {
    let Ok(names) = target.names_up_to(rooted_fd::REMOVAL_BATCH) else {
        return;
    };
    for name in names {
        if !name.to_string_lossy().starts_with(DROPPED_PREFIX) {
            continue;
        }
        if relocation::remove_bounded(target, &name, budget).is_err() && budget.clock().is_err() {
            return;
        }
    }
}

/// The lane target, opened from its parent without following a link, and its
/// `debug/`, opened relative to it without following one, on its file system.
#[cfg(unix)]
fn open_lane_debug(
    lane: &WorkerLane,
) -> Result<(rooted_fd::Dir, rooted_fd::Dir), (WarmingRelocationReason, String)> {
    let outside = |what: &str| {
        (
            WarmingRelocationReason::OutsideLayout,
            format!("{what}: its outputs are not checked"),
        )
    };
    let unreadable = |what: &str, error: io::Error| {
        (
            WarmingRelocationReason::Unreadable,
            format!("{what} cannot be opened ({error}): its outputs are not checked"),
        )
    };
    let target = match lane.open_in_write_root(&lane.cargo_target_dir, false) {
        Ok(Some(target)) => target,
        Ok(None) => return Err(outside("the lane target is gone")),
        Err(error) if rooted_fd::Dir::is_link_refusal(&error) => {
            return Err(outside("the lane target is a link"))
        }
        Err(error) if rooted_fd::Dir::is_not_a_directory(&error) => {
            return Err(outside("the lane target is no directory"))
        }
        Err(error) => return Err(unreadable("the lane target", error)),
    };
    let debug = match target.open_child(DEBUG_DIR) {
        Ok(Some(debug)) => debug,
        Ok(None) => return Err(outside("the lane target has no debug/ any more")),
        Err(error)
            if rooted_fd::Dir::is_link_refusal(&error)
                || rooted_fd::Dir::is_not_a_directory(&error) =>
        {
            return Err(outside(
                "the lane target's debug/ is a link or no directory",
            ))
        }
        Err(error) => return Err(unreadable("the lane target's debug/", error)),
    };
    let device = target
        .device()
        .map_err(|error| unreadable("the lane target", error))?;
    match rooted_fd::Dir::other_file_system(&debug, OsStr::new(DEBUG_DIR), device) {
        Ok(false) => Ok((target, debug)),
        Ok(true) => Err(outside(
            "the lane target's debug/ is on another file system",
        )),
        Err(error) => Err(unreadable("the lane target's debug/", error)),
    }
}

#[cfg(not(unix))]
fn open_lane_debug(
    _lane: &WorkerLane,
) -> Result<(rooted_fd::Dir, rooted_fd::Dir), (WarmingRelocationReason, String)> {
    Err((
        WarmingRelocationReason::OutsideLayout,
        "no rooted directory here: the lane's outputs are not checked".into(),
    ))
}

const CANCELLED_NOTE: &str =
    "the warm-up was cancelled before the relocation: the lane is kept as it is";
/// KT-2226 — a warm-up given up on clones no seed: the lane is the worker's.
const GIVEN_UP_SEEDING: &str = "the warm-up was given up on: no seed is cloned into the lane";
const GIVEN_UP_NOTE: &str = "the warm-up was given up on: the lane is left to the worker, as it is";

/// What relocating a fresh clone did and came to, still saying that the
/// lane's earlier `debug/` was removed first (and counting the time that took).
fn after_removal(
    relocated: Option<RelocationReport>,
    repaired: &Option<PresentRepair>,
) -> Option<(RelocationReport, WarmingRelocationStatus)> {
    let Some(PresentRepair::Removed { report, .. }) = repaired else {
        return relocated.map(|relocated| {
            let status = clone_status(&relocated);
            (relocated, status)
        });
    };
    Some(match relocated {
        Some(relocated) => {
            let status = clone_status(&relocated);
            (
                RelocationReport {
                    duration_ms: relocated.duration_ms + report.duration_ms,
                    reason: report.reason,
                    note: report.note.clone(),
                    ..relocated
                },
                status,
            )
        }
        // Nothing seeded the lane again: what the check found, and that it went.
        None => (report.clone(), WarmingRelocationStatus::Removed),
    })
}

/// A lane `debug/` proven to name another target that could not be
/// relocated: moved aside whole by one `renameat` in the lane target (same
/// file system; Cargo's lock files leave with it, so a build that starts makes
/// a new `debug/` and never one half-deleted), then removed within the check's
/// budget by an `unlinkat` walk that follows no link and crosses no mount
/// point. What a bound or an error leaves of it, the next warm-up removes.
/// When it cannot be moved, its warm marker goes, so the lane's first build
/// runs again rather than being vouched for. Never once the warm-up is
/// cancelled or given up on (KT-2226: the lane is the worker's then), and
/// never when the lane's `debug` is no longer the directory surveyed.
fn remove_present(
    target: &rooted_fd::Dir,
    debug: &rooted_fd::Dir,
    cancel: &CancellationToken,
    report: RelocationReport,
    reason: &str,
    budget: &mut relocation::Budget,
) -> PresentRepair {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let found = "the lane target's debug/ names another target";
    if warm_beacon::thread_given_up() || cancel.is_cancelled() {
        let (code, why) = if cancel.is_cancelled() {
            (WarmingRelocationReason::Cancelled, CANCELLED_NOTE)
        } else {
            (WarmingRelocationReason::GivenUp, GIVEN_UP_NOTE)
        };
        return PresentRepair::LeftAsIs(RelocationReport {
            reason: Some(code),
            note: Some(format!("{found}, and {reason}; {why}")),
            ..report
        });
    }
    let left = |report: RelocationReport, note: String| {
        PresentRepair::LeftAsIs(RelocationReport {
            note: Some(note),
            ..report
        })
    };
    let surveyed = debug.dev_ino();
    let current = target
        .open_child(DEBUG_DIR)
        .and_then(|current| current.map(|dir| dir.dev_ino()).transpose());
    match (surveyed, current) {
        (Ok(surveyed), Ok(Some(current))) if surveyed == current => {}
        _ => {
            return left(
                report,
                format!(
                    "{found}, and {reason}; its debug/ is no longer the directory checked: \
                     left as it is"
                ),
            )
        }
    }
    let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let aside = format!("{DROPPED_PREFIX}{}-{next}", std::process::id());
    match target.rename_from(target, DEBUG_DIR, &aside) {
        Ok(()) => {
            let note = match relocation::remove_bounded(target, &aside, budget) {
                Ok(()) => format!("{found}, and {reason}: removed"),
                Err(error) => format!(
                    "{found}, and {reason}: moved aside, and removed in part ({error}); the \
                     next warm-up removes the rest"
                ),
            };
            PresentRepair::Removed {
                report: RelocationReport {
                    note: Some(note),
                    ..report
                },
                removed: true,
            }
        }
        Err(moved) => match target.unlink_file(OsStr::new(WARM_MARKER)) {
            Ok(()) => PresentRepair::Removed {
                report: RelocationReport {
                    note: Some(format!(
                        "{found}, and {reason}; it cannot be moved aside ({moved}): its warm \
                         marker is removed, so its first build runs"
                    )),
                    ..report
                },
                removed: false,
            },
            Err(unlinked) if unlinked.kind() == io::ErrorKind::NotFound => PresentRepair::Removed {
                report: RelocationReport {
                    note: Some(format!(
                        "{found}, and {reason}; it cannot be moved aside ({moved}), and it \
                             has no warm marker: its first build runs"
                    )),
                    ..report
                },
                removed: false,
            },
            Err(unlinked) => left(
                report,
                format!(
                    "{found}, and {reason}; it cannot be moved aside ({moved}) nor its warm \
                     marker removed ({unlinked}): left as it is"
                ),
            ),
        },
    }
}

/// [`task_worker_seed_portable::drop_foreign_units`] on a private copy; a copy
/// that cannot be checked is removed, never kept (it may hold stale units).
fn drop_foreign(
    debug: &Path,
    built_in: &Path,
    ignored: &[PathBuf],
) -> Result<PortabilityReport, String> {
    task_worker_seed_portable::drop_foreign_units(debug, built_in, ignored).map_err(|error| {
        let _ = std::fs::remove_dir_all(debug);
        format!(
            "the clone could not be checked for units naming {} ({error}): removed, the lane starts cold",
            built_in.display()
        )
    })
}

/// The seed alignment of `root` in the main checkout runs the lane's first
/// build there (KT-1727: never a separate `cargo build`).
fn alignment_commands(
    root: &RustRoot,
    main: &Path,
    plan: Option<&WarmPlan>,
) -> Vec<(PathBuf, Vec<String>)> {
    first_build_commands_in(main, root, plan)
}

/// The lane's first builds of `root`: the plan's, from the repository root as
/// the validations run; else the default build in the crate.
fn first_build_commands(
    lane: &WorkerLane,
    root: &RustRoot,
    plan: Option<&WarmPlan>,
) -> Vec<(PathBuf, Vec<String>)> {
    first_build_commands_in(&lane.worktree, root, plan)
}

fn first_build_commands_in(
    checkout: &Path,
    root: &RustRoot,
    plan: Option<&WarmPlan>,
) -> Vec<(PathBuf, Vec<String>)> {
    let label = root.label();
    let mut commands: Vec<(PathBuf, Vec<String>)> = plan
        .map(|plan| {
            plan.builds_of(&label)
                .map(|build| (checkout.to_path_buf(), build.args.clone()))
                .collect()
        })
        .unwrap_or_default();
    if commands.is_empty() || plan.is_some_and(|plan| plan.keeps_default(&label)) {
        let dir = root.in_checkout(checkout);
        let args = first_build_args(&dir);
        commands.push((dir, args));
    }
    commands
}

/// `build` with its duration added to `total_ms`, and the total reported.
fn with_total(build: FirstBuild, total_ms: &mut u64) -> FirstBuild {
    match build {
        FirstBuild::Succeeded { duration_ms } => {
            *total_ms += duration_ms;
            FirstBuild::Succeeded {
                duration_ms: *total_ms,
            }
        }
        FirstBuild::Failed {
            duration_ms,
            detail,
        } => FirstBuild::Failed {
            duration_ms: *total_ms + duration_ms,
            detail,
        },
        FirstBuild::TimedOut { duration_ms } => FirstBuild::TimedOut {
            duration_ms: *total_ms + duration_ms,
        },
        FirstBuild::Cancelled { duration_ms } => FirstBuild::Cancelled {
            duration_ms: *total_ms + duration_ms,
        },
        skipped @ (FirstBuild::Skipped { .. }
        | FirstBuild::NotWarmable { .. }
        | FirstBuild::Stalled { .. }
        | FirstBuild::WaitExceeded { .. }) => skipped,
    }
}

/// The program and arguments that run a declared command through the host's shell.
fn shell_for(command: &str) -> (String, Vec<String>) {
    if cfg!(windows) {
        ("cmd".into(), vec!["/C".into(), command.into()])
    } else {
        ("sh".into(), vec!["-c".into(), command.into()])
    }
}

/// KT-1736 — the arguments of the lane's first build in `manifest_dir`.
///
/// A worker's first command is a targeted `cargo test --lib <filter>`, so the
/// warm-up builds what that needs: the dependency graph (dev profile, which the
/// test profile inherits) and the crate's own **lib test binary**. It no longer
/// builds every `tests/*.rs` integration binary: each one links the whole crate
/// again, and on a loaded host that did not fit the bound (the warm-ups of
/// 2026-11-12 ended `timed_out`). The integration binaries are built by the
/// validations that run them.
///
/// A manifest with no library target has no lib test binary to name (`--lib`
/// would be an error), so it keeps the whole-package build.
fn first_build_args(manifest_dir: &Path) -> Vec<String> {
    let mut args = vec!["test".to_string()];
    if project_toolchains::has_lib_target(manifest_dir) {
        args.push("--lib".into());
    }
    args.extend(["--no-run", "--locked", "--offline"].map(String::from));
    args
}

/// Will warming this worktree's lane run a first build? Side-effect free: the
/// launch uses it to decide whether the worker's start has to wait for one (and
/// is therefore handed to a background task) or can go on at once.
pub fn first_build_pending(work_dir: &Path, validations: &[String]) -> bool {
    let Ok(worktree) = work_dir.canonicalize() else {
        return false;
    };
    let Ok(lane) = WorkerLane::for_worktree(&worktree) else {
        return false;
    };
    let effective =
        task_worker_lane_settings::effective_for(&lane.worktree, lane.main_checkout.as_deref());
    let (roots, _) = project_toolchains::select_roots(
        project_toolchains::rust_roots(&lane.worktree),
        effective.rust_roots.as_deref(),
    );
    let command = effective.first_build_command.as_deref();
    let Some(hash) = warm_key(&roots, command) else {
        return false;
    };
    // Keyed as the warm-up keys its marks: with the plan when it applies.
    let plan = tree_plan(&lane.worktree, validations)
        .filter(|_| effective.rust_roots.is_none() && command.is_none());
    let units = warm_units(
        &roots,
        command,
        Some(&hash),
        &effective.compiler_env,
        plan.as_ref(),
    );
    let marker = usable_marker(&lane, roots.is_empty());
    // A root that failed before in another lane is only known once the seed's
    // target is resolved (a `cargo metadata` run): it counts as pending here, and
    // the warm-up itself then skips it at once.
    units
        .iter()
        .any(|unit| marked(marker.as_ref(), unit, Some(&hash)).is_none())
}

/// Provision the lane of `work_dir`, then [`warm_lane`] it with the host's
/// settings and gate. Never fails: a lane that cannot be prepared is recorded
/// as not applicable, with the reason.
///
/// KT-1980 — `validations` are the commands of the execution's principal-owned
/// gates. When the [`task_worker_warm_skip`] rule says none of them can start a
/// build of a warm unit, the lane is provisioned but not warmed: no seed
/// alignment, no seed clone, no first build, and the record says why.
pub fn warm_worktree(
    work_dir: &Path,
    validations: &[String],
    integration_branch: Option<&str>,
    seed_fetch: Option<SeedFetch>,
    runner: &dyn ProbeRunner,
    cancel: &CancellationToken,
    on_wait: impl FnOnce(usize),
) -> WarmStartRecord {
    let provisioning = Instant::now();
    warm_beacon::mark(WarmingStepKind::LaneProvision);
    match prepare_launch(work_dir) {
        Ok((lane, provisioned)) => {
            let provision_ms = provisioning.elapsed().as_millis() as u64;
            let effective = task_worker_lane_settings::effective_for(
                &lane.worktree,
                lane.main_checkout.as_deref(),
            );
            let settings = WarmStartSettings::from_host_with_timeout(
                effective.configured_first_build_timeout(),
            );
            if let WarmDecision::Skip(skip) =
                task_worker_warm_skip::decide(validations, effective.first_build_command.as_deref())
            {
                return WarmStartRecord {
                    provision_ms: Some(provision_ms),
                    ..WarmStartRecord::skipped_by_validations(skip, settings.build_jobs)
                };
            }
            let plan = tree_plan(&lane.worktree, validations);
            let seed_runner = SeedRunner::host();
            let integration_seed = match (integration_branch, lane.main_checkout.clone()) {
                (Some(branch), Some(repo)) => Some(IntegrationSeedHost {
                    fetch: seed_fetch,
                    repo,
                    branch: branch.to_string(),
                    runner: &seed_runner,
                }),
                _ => None,
            };
            let host = WarmHost {
                seed_alignment: effective.seed_alignment,
                compiler_env: effective.compiler_env,
                first_build_command: effective.first_build_command,
                rust_roots: effective.rust_roots,
                metadata: &project_toolchains::host_cargo_metadata,
                seed_runner: &ProcessProbeRunner,
                lock_wait: task_worker_seed_align::DEFAULT_LOCK_WAIT,
                plan,
                integration_seed,
            };
            WarmStartRecord {
                provision_ms: Some(provision_ms),
                ..warm_lane_cancellable(
                    &lane,
                    &provisioned,
                    &settings,
                    &host,
                    host_build_gate(),
                    runner,
                    &clone_tree,
                    cancel,
                    on_wait,
                )
            }
        }
        Err(error) => WarmStartRecord::not_applicable(
            &format!("the worker lane could not be prepared: {error}"),
            WarmStartSettings::from_host().build_jobs,
        ),
    }
}

/// KT-1727 — the warm plan of `validations` on the tree `tree`: the lane's own
/// worktree, or the seed checkout at the tip (one derivation, one key).
pub(crate) fn tree_plan(tree: &Path, validations: &[String]) -> Option<WarmPlan> {
    task_worker_warm_plan::derive(validations, tree, &project_toolchains::rust_roots(tree))
}

/// KT-1727 — bring the integration seed of `branch` to its new tip once Kronn
/// integrated a candidate there, so the next lane only clones it. Seeds of
/// branches that are gone are removed first. Runs on the calling thread through
/// a slot of the host's build gate; never raises.
pub fn refresh_integration_seed(
    repo: &Path,
    branch: &str,
    validations: &[String],
    fetch: Option<SeedFetch>,
) -> Option<SeedRefresh> {
    refresh_integration_seed_with(
        repo,
        branch,
        validations,
        &SeedRunner::host(),
        host_build_gate(),
        fetch,
    )
}

/// The post-integration refresh running per seed root: a newer integration
/// cancels it, so only the newest tip builds.
type SeedRefreshes = Mutex<std::collections::HashMap<PathBuf, (u64, CancellationToken)>>;

fn seed_refreshes() -> &'static SeedRefreshes {
    static RUNNING: OnceLock<SeedRefreshes> = OnceLock::new();
    RUNNING.get_or_init(SeedRefreshes::default)
}

/// [`refresh_integration_seed`] with its runner, gate and fetch given.
pub(crate) fn refresh_integration_seed_with(
    repo: &Path,
    branch: &str,
    validations: &[String],
    runner: &SeedRunner,
    gate: &BuildGate,
    fetch: Option<SeedFetch>,
) -> Option<SeedRefresh> {
    let root = integration_seed::SeedLayout::of(repo, branch).root;
    let (generation, cancel) = {
        let mut running = seed_refreshes().lock().unwrap_or_else(|e| e.into_inner());
        // Global: a generation is never reused once an entry is removed.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let generation = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some((_, older)) = running.get(&root) {
            older.cancel();
        }
        let cancel = CancellationToken::new();
        running.insert(root.clone(), (generation, cancel.clone()));
        (generation, cancel)
    };
    let outcome = refresh_newest(repo, branch, validations, runner, gate, fetch, &cancel);
    let mut running = seed_refreshes().lock().unwrap_or_else(|e| e.into_inner());
    if running
        .get(&root)
        .is_some_and(|(current, _)| *current == generation)
    {
        running.remove(&root);
    }
    outcome
}

fn refresh_newest(
    repo: &Path,
    branch: &str,
    validations: &[String],
    runner: &SeedRunner,
    gate: &BuildGate,
    fetch: Option<SeedFetch>,
    cancel: &CancellationToken,
) -> Option<SeedRefresh> {
    for removed in integration_seed::prune_gone(repo) {
        tracing::info!(seed = %removed.display(), "seed of a gone branch removed");
    }
    // KT-2244 — a seed kept before its outputs were relocated is, once.
    for repaired in integration_seed::repair_all(repo) {
        tracing::info!(seed = %repaired.display(), "seed outputs relocated to its target");
    }
    let names_cargo = validations.iter().any(|command| {
        command
            .split_whitespace()
            .any(|word| task_worker_warm_skip::base_name(word) == "cargo")
    });
    if !names_cargo {
        return None;
    }
    let settings = WarmStartSettings::from_host_with_timeout(
        task_worker_lane_settings::effective_for(repo, Some(repo)).configured_first_build_timeout(),
    );
    let layout = integration_seed::SeedLayout::of(repo, branch);
    // KT-2260 — the build has the seed's own bound; the wait, a lane's for its slot.
    let seed_bound = integration_seed::build_bound(&layout);
    let deadline = Instant::now() + slot_wait(&settings, seed_bound);
    // Read from the tip's tree, as a lane at the tip reads its own worktree.
    let inputs = |checkout: &Path| {
        let plan = tree_plan(checkout, validations)?;
        let effective = task_worker_lane_settings::effective_for(checkout, Some(repo));
        let mut build_env: Vec<(String, OsString)> = vec![
            ("CARGO_NET_OFFLINE".into(), OsString::from("true")),
            (
                CARGO_BUILD_JOBS_NAME.into(),
                OsString::from(settings.build_jobs.to_string()),
            ),
        ];
        build_env.extend(
            effective
                .compiler_env
                .iter()
                .map(|(name, value)| (name.clone(), OsString::from(value))),
        );
        let first = plan
            .roots()
            .into_iter()
            .next()
            .unwrap_or_else(|| ".".into());
        let bootstrap = bootstrap_dir(repo, &first)
            .and_then(|dir| project_toolchains::host_cargo_metadata(&dir).ok())
            .map(|metadata| (metadata.target_directory, repo.to_path_buf()));
        Some(SeedInputs {
            builds: plan.builds,
            compiler_env: effective.compiler_env,
            build_env,
            bootstrap,
        })
    };
    let request = RefreshRequest {
        repo,
        branch,
        inputs: &inputs,
        timeout: seed_bound,
        lock_wait: integration_seed::BRIEF_LOCK_WAIT,
        fetch,
    };
    loop {
        // The seed is waited for without a build slot: a slot goes to a build.
        let left = deadline.saturating_duration_since(Instant::now());
        match integration_seed::wait_free(&layout, left, cancel) {
            Ok(true) => {}
            Ok(false) => {
                let reason = if cancel.is_cancelled() {
                    "cancelled: a newer integration refreshes the seed".to_string()
                } else {
                    integration_seed::BUSY.to_string()
                };
                return Some(SeedRefresh::Failed { reason });
            }
            Err(error) => {
                return Some(SeedRefresh::Failed {
                    reason: format!("the seed lock cannot be taken: {error}"),
                })
            }
        }
        let left = deadline.saturating_duration_since(Instant::now());
        let permit =
            match gate.acquire_within(repo, settings.max_concurrent_builds, left, cancel, |_| {}) {
                GateWait::Acquired(permit) => permit,
                GateWait::TimedOut | GateWait::Cancelled => return None,
            };
        let refresh = integration_seed::refresh(&request, runner, cancel);
        drop(permit);
        let busy =
            matches!(&refresh, SeedRefresh::Failed { reason } if reason == integration_seed::BUSY);
        if !busy || cancel.is_cancelled() || Instant::now() >= deadline {
            return Some(refresh);
        }
    }
}

/// Where the main checkout's target of the seed's first root is asked of Cargo:
/// a plain directory of the repository, never under its `target/` (the seeds).
fn bootstrap_dir(repo: &Path, first: &str) -> Option<PathBuf> {
    let relative = Path::new(first);
    let plain = relative.components().all(|part| {
        matches!(
            part,
            std::path::Component::Normal(_) | std::path::Component::CurDir
        )
    });
    if !plain || relative.starts_with("target") {
        return None;
    }
    let dir = repo.join(relative);
    let real = dir.canonicalize().ok()?;
    let seeds = integration_seed::seeds_dir(repo);
    let seeds = seeds.canonicalize().unwrap_or(seeds);
    (real.starts_with(repo.canonicalize().ok()?) && !real.starts_with(seeds)).then_some(dir)
}

#[cfg(test)]
#[path = "task_worker_lane_warm_test.rs"]
mod task_worker_lane_warm_test;
