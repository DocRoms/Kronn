//! KT-1727 — one warm seed per integration branch, owned and built by Kronn.
//!
//! A worker lane used to be seeded from the main checkout's `target/debug`: the
//! owner's live target, built by other commands (`cargo build`, the dev backend)
//! from another commit at another path. Every lane then rebuilt most of what its
//! first build needed. Here Kronn keeps, per (project, integration branch):
//!
//! * a checkout of the branch tip at `<repo>/target/kronn-seed/<branch>/checkout`,
//!   written by `git read-tree` from the commit (so only changed files are
//!   rewritten on a refresh), never by a worker;
//! * a target beside it, built there with exactly the lanes' first-build
//!   commands (derived from the validations, [`crate::core::task_worker_warm_plan`])
//!   and compiler environment;
//! * a state file naming the commit and the key it was built for.
//!
//! Integrated code is not trusted: it was written by workers. Every build runs
//! under the lane sandbox profile ([`crate::core::task_worker_sandbox`]) with the
//! seed's target as its only write root (the checkout is read-only to it) and no
//! network, in a session Kronn ends once the build exits; the dependencies are
//! fetched beforehand through KT-1649's lock-only path
//! (`task_worker_dep_fetch::seed_fetch`, handed in as a [`SeedFetch`]), never in
//! the checkout. A tree holding a symlink that resolves outside the checkout is
//! not read nor built, a target holding any symlink is never kept, and every
//! refusal wipes the target. A host with no usable sandbox builds no seed: its
//! lanes seed as before.
//!
//! Nothing here is under a worker's write roots (its worktree and its own lane
//! target), and a lane uses the seed only when the seed's commit is both the
//! branch tip and the lane's own HEAD, built for the same commands and
//! environment ([`usable`]). The lane target is never a source.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::core::background_priority::Priority;
use crate::core::integration_seed_relocate::{relocate, Durability};
use crate::core::task_worker_env::{ProbeCommand, ProbeRunner, SessionEndingProbeRunner};
use crate::core::task_worker_sandbox::{Mechanism, SandboxPolicy, SandboxedProbeRunner};
use crate::core::task_worker_warm_plan::PlannedBuild;

/// Under the repository's `target/`, beside the lane targets (`target/wt-*`).
pub const SEEDS_DIR: &str = "kronn-seed";
const STATE_FILE: &str = "seed.json";
const FAILED_FILE: &str = "failed.json";
const BRANCH_FILE: &str = "branch";
const LOCK_FILE: &str = ".lock";
const INDEX_FILE: &str = "index";
const STATE_VERSION: u32 = 1;
const LOCK_POLL: Duration = Duration::from_millis(100);
/// Why a refresh did not start: the seed's lock stayed held.
pub const BUSY: &str = "another refresh or a lane's clone holds the seed";
/// A seed being removed is renamed to this suffix first, so no locker reopens it.
const REMOVING_SUFFIX: &str = ".removing";
/// The shortest wait for the seed's lock: a process another thread forks holds
/// a copy of the lock's descriptor until it execs.
pub const BRIEF_LOCK_WAIT: Duration = Duration::from_secs(2);
/// KT-2260 — the seed's own measure, beside its state: the longest build it took.
const MEASURE_FILE: &str = "measure.json";
/// KT-2260 — a seed build's bound before the seed has a measure.
pub const DEFAULT_BUILD_BOUND: Duration = Duration::from_secs(90 * 60);
/// KT-2260 — the most a seed build may take, whatever it measured.
pub const MAX_BUILD_BOUND: Duration = Duration::from_secs(3 * 60 * 60);

/// Where one integration branch's seed lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedLayout {
    pub root: PathBuf,
    pub checkout: PathBuf,
    pub target: PathBuf,
}

impl SeedLayout {
    pub fn of(repo: &Path, branch: &str) -> Self {
        Self::at(seeds_dir(repo).join(branch_slug(branch)))
    }

    fn at(root: PathBuf) -> Self {
        Self {
            checkout: root.join("checkout"),
            target: root.join("target"),
            root,
        }
    }

    fn state_path(&self) -> PathBuf {
        self.root.join(STATE_FILE)
    }

    fn failed_path(&self) -> PathBuf {
        self.root.join(FAILED_FILE)
    }

    /// A name under the seed root no earlier refresh used: a build directory
    /// is never one a process an earlier build left can still write.
    fn fresh(&self, prefix: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let next = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.root
            .join(format!("{prefix}{}-{nanos}-{next}", std::process::id()))
    }
}

/// What a build directory is named while its builds run, once frozen, and while
/// it is removed.
const BUILD_PREFIX: &str = "build-";
const FROZEN_PREFIX: &str = ".built-";
const CHECKED_PREFIX: &str = ".checked-";
const REMOVING_PREFIX: &str = ".removing-";

/// Test builds only: lets a test act, at a named point, as a process an earlier
/// build left behind.
#[cfg(test)]
pub(crate) mod test_hook {
    use std::cell::RefCell;

    type Action = Box<dyn FnMut()>;

    thread_local! {
        static AT: RefCell<Vec<(&'static str, Action)>> = RefCell::new(Vec::new());
    }

    pub fn set(point: &'static str, action: impl FnMut() + 'static) {
        AT.with(|at| at.borrow_mut().push((point, Box::new(action))));
    }

    pub fn clear() {
        AT.with(|at| at.borrow_mut().clear());
    }

    pub fn reach(point: &str) {
        AT.with(|at| {
            for (at_point, action) in at.borrow_mut().iter_mut() {
                if *at_point == point {
                    action();
                }
            }
        });
    }
}

#[cfg(not(test))]
pub(crate) mod test_hook {
    #[inline]
    pub fn reach(_point: &str) {}
}

/// Remove `path` (an entry of the seed root, a link never followed).
fn remove_entry(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            let _ = std::fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(path);
        }
        Err(_) => {}
    }
}

/// Move `path`, an entry of the seed root a sandbox may have written, to a name
/// no sandbox can write, then remove it there.
fn remove_aside(layout: &SeedLayout, path: &Path) {
    let aside = layout.fresh(REMOVING_PREFIX);
    if std::fs::rename(path, &aside).is_ok() {
        remove_entry(&aside);
    }
}

/// What earlier refreshes left in the seed root: build directories (a process a
/// build left may still write one), frozen or half-removed ones.
fn sweep(layout: &SeedLayout) {
    for entry in std::fs::read_dir(&layout.root)
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(BUILD_PREFIX) || name == "tmp" {
            remove_aside(layout, &entry.path());
        } else if [FROZEN_PREFIX, CHECKED_PREFIX, REMOVING_PREFIX]
            .iter()
            .any(|prefix| name.starts_with(prefix))
        {
            remove_entry(&entry.path());
        }
    }
    // KT-2244 — what a relocation a crash stopped left in the kept target.
    remove_entry(
        &layout
            .target
            .join("debug")
            .join(crate::core::integration_seed_relocate::STAGING_DIR),
    );
}

/// Every seed of `repo` lives here.
pub fn seeds_dir(repo: &Path) -> PathBuf {
    repo.join("target").join(SEEDS_DIR)
}

/// A path segment for a branch name: `integ/0.15.4` → `integ_0.15.4-<hash>` (the
/// hash keeps two names that sanitize alike apart).
fn branch_slug(branch: &str) -> String {
    let readable: String = branch
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let hash = crate::core::project_toolchains::text_hash(branch);
    format!("{}-{}", readable.trim_start_matches('.'), &hash[..8])
}

/// What a seed was built for: the commands and the compiler environment.
pub(crate) fn seed_key(builds: &[PlannedBuild], compiler_env: &[(String, String)]) -> String {
    let mut env = compiler_env.to_vec();
    env.sort();
    let text = serde_json::to_string(&(builds, env)).unwrap_or_default();
    crate::core::project_toolchains::text_hash(&text)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SeedState {
    version: u32,
    branch: String,
    commit: String,
    key: String,
    builds: Vec<PlannedBuild>,
    built_unix: u64,
    build_ms: u64,
    /// KT-2244 — the version of the relocation the kept target went through:
    /// at [`RELOCATION`], its outputs name the kept target and nothing else. A
    /// seed kept before that is relocated once, in place ([`repair_all`], or
    /// its next refresh at the same tip).
    #[serde(default)]
    relocation: u32,
}

/// KT-2244 — the outputs name the target they live in, whatever target they
/// were built in (a build directory, the owner's target).
const RELOCATION: u32 = 1;

/// A build that failed at (commit, key): no lane retries it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SeedFailure {
    commit: String,
    key: String,
    reason: String,
}

/// KT-2260 — the longest build the seed measured: one that ended built, or that
/// ran out of its bound (it took at least that long).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct SeedMeasure {
    longest_build_ms: u64,
}

/// A seed a lane may clone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsableSeed {
    pub layout: SeedLayout,
    pub commit: String,
}

/// `git` in the registered project checkout `repo` (never a worker's worktree).
fn repo_git(repo: &Path) -> Command {
    // lane-git-allow: the registered project checkout, not a worker's worktree.
    let mut command = crate::core::cmd::project_git_cmd();
    command.current_dir(repo);
    command
}

fn output_line(command: Command, what: &str) -> Result<String, String> {
    let output = crate::core::lane_git::snapshot::bounded_output(command, what)?;
    if !output.status.success() {
        return Err(format!(
            "git {what} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// The commit at the tip of the local branch `branch` of `repo`.
pub fn branch_tip(repo: &Path, branch: &str) -> Result<String, String> {
    let mut command = repo_git(repo);
    command.args([
        "rev-parse",
        "--verify",
        &format!("refs/heads/{branch}^{{commit}}"),
    ]);
    output_line(command, "rev-parse")
}

/// The commit checked out in the worker's `worktree`, read through `lane_git`.
pub fn head_of(worktree: &Path) -> Result<String, String> {
    let mut command = crate::core::lane_git::git(worktree)?;
    command.args(["rev-parse", "--verify", "HEAD^{commit}"]);
    output_line(command, "rev-parse")
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn read_state(layout: &SeedLayout) -> Option<SeedState> {
    read_json::<SeedState>(&layout.state_path()).filter(|state| state.version == STATE_VERSION)
}

/// The seed of `branch` when a lane at `lane_head` may clone it, else why not.
/// It must have been built for `key`, at a commit that is both the branch tip
/// and `lane_head`: a seed of an older or another commit is never used.
pub fn usable(repo: &Path, branch: &str, lane_head: &str, key: &str) -> Result<UsableSeed, String> {
    let layout = SeedLayout::of(repo, branch);
    let state = read_state(&layout).ok_or("the integration seed is not built")?;
    if state.branch != branch {
        return Err("the integration seed belongs to another branch".into());
    }
    if state.key != key {
        return Err(
            "the integration seed was built for other commands or another compiler environment"
                .into(),
        );
    }
    let tip = branch_tip(repo, branch)?;
    if state.commit != tip {
        return Err(format!(
            "the integration seed is at {} but {branch} is at {}",
            short(&state.commit),
            short(&tip)
        ));
    }
    if state.commit != lane_head {
        return Err(format!(
            "the lane is at {}, not at the integration seed's {}",
            short(lane_head),
            short(&state.commit)
        ));
    }
    if !layout.target.join("debug").is_dir() {
        return Err("the integration seed has no target/debug".into());
    }
    Ok(UsableSeed {
        layout,
        commit: state.commit,
    })
}

/// Whether the seed's state still names `commit` (a refresh removes it first).
pub(crate) fn still_at(layout: &SeedLayout, commit: &str) -> bool {
    read_state(layout).is_some_and(|state| state.commit == commit)
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(10)]
}

/// What the seed is built with, read from the seed's own checkout once it holds
/// the tip: a lane at that tip reads the same tree, so derives the same key.
#[derive(Debug, Clone, Default)]
pub struct SeedInputs {
    pub builds: Vec<PlannedBuild>,
    pub compiler_env: Vec<(String, String)>,
    /// The rest of the builds' environment (offline switch, jobs, Cargo home);
    /// the target directory is the seed's own.
    pub build_env: Vec<(String, OsString)>,
    /// A warm target to start from the first time (the main checkout's), with
    /// the checkout it was built in: its units that name that checkout are
    /// dropped before anything builds.
    pub bootstrap: Option<(PathBuf, PathBuf)>,
}

/// How the seed's builds run: the host's sandbox mechanism (or why it has
/// none) and the process runner under it. The KT-1649 fetch uses `inner`.
#[derive(Clone)]
pub struct SeedRunner {
    pub mechanism: Arc<dyn Fn() -> Result<Mechanism, String> + Send + Sync>,
    pub inner: Arc<dyn ProbeRunner>,
}

impl SeedRunner {
    /// The host's own sandbox, once proven usable, and real processes whose
    /// session ends with them.
    pub fn host() -> Self {
        Self {
            mechanism: Arc::new(Mechanism::usable_on_host),
            inner: Arc::new(SessionEndingProbeRunner),
        }
    }
}

/// KT-1649's lock-only fetch of what the `Cargo.lock` in `lock_dir` (inside the
/// seed `checkout`) references: given by a caller that can reach it, run with
/// the unconfined `runner` (it needs the network, never the checkout).
pub type SeedFetch = Arc<dyn Fn(&Path, &Path, &dyn ProbeRunner, &CancellationToken) + Send + Sync>;

/// What a refresh needs.
pub struct RefreshRequest<'a> {
    pub repo: &'a Path,
    pub branch: &'a str,
    /// The builds and their environment, read from the checkout at the tip;
    /// `None` when that tree has nothing to seed.
    pub inputs: &'a dyn Fn(&Path) -> Option<SeedInputs>,
    /// The builds' bound: the seed's own ([`build_bound`]), not a lane's.
    pub timeout: Duration,
    /// How long to wait for a refresh in progress (a lane does not wait).
    pub lock_wait: Duration,
    pub fetch: Option<SeedFetch>,
}

/// How a refresh ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SeedRefresh {
    /// Built (or already built) for the branch tip.
    Built {
        commit: String,
        build_ms: u64,
        rebuilt: bool,
    },
    Failed {
        reason: String,
    },
}

/// Bring the seed of `request.branch` to the branch tip and build it. Holds the
/// seed's lock for the whole refresh, so a lane never clones a half-built seed.
/// The caller holds a slot of the host's build gate.
pub fn refresh(
    request: &RefreshRequest<'_>,
    runner: &SeedRunner,
    cancel: &CancellationToken,
) -> SeedRefresh {
    let failed = |reason: String| SeedRefresh::Failed { reason };
    let mechanism = match (runner.mechanism)() {
        Ok(mechanism) => mechanism,
        Err(reason) => {
            return failed(format!(
                "no sandbox can confine the seed's builds on this host ({reason}): no seed is \
                 built, lanes seed as before"
            ))
        }
    };
    let layout = SeedLayout::of(request.repo, request.branch);
    if let Err(error) = std::fs::create_dir_all(&layout.root) {
        return failed(format!("cannot create {}: {error}", layout.root.display()));
    }
    let _ = std::fs::write(layout.root.join(BRANCH_FILE), request.branch);
    let lock = match lock(&layout, true, request.lock_wait, cancel) {
        Ok(Some(lock)) => lock,
        Ok(None) => return failed(BUSY.into()),
        Err(error) => return failed(format!("the seed lock cannot be taken: {error}")),
    };
    // Read under the lock: a refresh that waited must not move the seed back.
    let commit = match branch_tip(request.repo, request.branch) {
        Ok(commit) => commit,
        Err(error) => return failed(error),
    };
    if !read_state(&layout).is_some_and(|state| state.commit == commit) {
        // From here the seed is in flux: no lane may take it until the state is back.
        let _ = std::fs::remove_file(layout.state_path());
    }
    sweep(&layout);
    if let Err(error) = check_out(request.repo, &layout, &commit) {
        let _ = std::fs::remove_file(layout.state_path());
        return failed(error);
    }
    // Before Kronn reads the tree: a link out of it could feed it any file.
    match links_leaving(request.repo, &layout, &commit) {
        Ok(links) if links.is_empty() => {}
        Ok(links) => {
            wipe(&layout);
            return failed(format!(
                "the tip holds symlinks that resolve outside its checkout ({}): not built",
                links.join(", ")
            ));
        }
        Err(error) => {
            let _ = std::fs::remove_file(layout.state_path());
            return failed(error);
        }
    }
    let Some(inputs) = (request.inputs)(&layout.checkout).filter(|i| !i.builds.is_empty()) else {
        let _ = std::fs::remove_file(layout.state_path());
        return failed("no validation builds a Rust root of the tip: nothing to seed".into());
    };
    if let Some(build) = inputs.builds.iter().find(|build| leaves_debug(&build.args)) {
        let _ = std::fs::remove_file(layout.state_path());
        return failed(format!(
            "`cargo {}` does not build into target/debug, the only directory a seed holds",
            build.args.join(" ")
        ));
    }
    let key = seed_key(&inputs.builds, &inputs.compiler_env);
    let kept = read_state(&layout)
        .filter(|state| state.commit == commit && state.key == key)
        .filter(|_| layout.target.join("debug").is_dir());
    if let Some(state) = kept {
        match relocate_kept(&layout, state) {
            Ok(()) => {
                return SeedRefresh::Built {
                    commit,
                    build_ms: 0,
                    rebuilt: false,
                }
            }
            // Never kept naming a directory that is gone: it is built again.
            Err(reason) => {
                tracing::warn!(seed = %layout.root.display(), "seed rebuilt: {reason}");
                wipe(&layout);
            }
        }
    }
    let _ = std::fs::remove_file(layout.state_path());
    if let Some(earlier) = read_json::<SeedFailure>(&layout.failed_path())
        .filter(|earlier| earlier.commit == commit && earlier.key == key)
    {
        return failed(format!(
            "the seed build already failed at {}: {}",
            short(&commit),
            earlier.reason
        ));
    }
    // What a refused build wrote is never built on.
    let give_up = |reason: String| {
        wipe(&layout);
        record_failure(&layout, &commit, &key, &reason);
        SeedRefresh::Failed { reason }
    };
    // The builds write a fresh directory, moved out of their profile's path once
    // they end: a process they left loses it, and Kronn checks a frozen tree.
    let work = layout.fresh(BUILD_PREFIX);
    if let Err(error) = std::fs::create_dir(&work) {
        return failed(format!("cannot create {}: {error}", work.display()));
    }
    let work_target = work.join("target");
    if std::fs::symlink_metadata(&layout.target).is_ok_and(|meta| meta.is_dir()) {
        if let Err(error) = std::fs::rename(&layout.target, &work_target) {
            remove_aside(&layout, &work);
            return failed(format!("the seed target cannot be moved in: {error}"));
        }
        // Before any build ran there: what it reads names where it now is.
        let moved_in = relocate(
            &work_target.join("debug"),
            &work_target,
            Durability::Throwaway,
        );
        if let Err(error) = moved_in {
            tracing::warn!(seed = %layout.root.display(), "seed built cold, its target not relocated: {error}");
            remove_entry(&work_target);
        }
    } else if let Some((target, built_in)) = &inputs.bootstrap {
        // Before any build ran there: nothing but Kronn writes it yet.
        bootstrap(&work_target, target, built_in);
    }
    let started = Instant::now();
    if let Some(fetch) = &request.fetch {
        for dir in lock_dirs(&layout.checkout, &inputs.builds) {
            fetch(&layout.checkout, &dir, runner.inner.as_ref(), cancel);
        }
    }
    let mut env = inputs.build_env.clone();
    env.retain(|(name, _)| name != "CARGO_TARGET_DIR");
    env.push(("CARGO_TARGET_DIR".into(), work_target.into_os_string()));
    let confined = SandboxedProbeRunner::new(
        Ok(seed_policy(&work)),
        Some(mechanism),
        runner.inner.clone(),
    );
    let mut ended: Result<(), String> = Ok(());
    for build in &inputs.builds {
        let outcome = confined.run_cancellable(
            &ProbeCommand {
                program: "cargo".into(),
                args: build.args.clone(),
                cwd: layout.checkout.clone(),
                env: env.clone(),
                timeout: request
                    .timeout
                    .saturating_sub(started.elapsed())
                    .max(Duration::from_secs(1)),
                priority: Priority::Background,
                clean_env: false,
            },
            cancel,
        );
        if cancel.is_cancelled() {
            ended = Err("cancelled".into());
            break;
        }
        if !outcome.success {
            ended = Err(format!(
                "`cargo {}` failed in the seed: {}{}",
                build.args.join(" "),
                outcome.detail,
                read_only_hint(&outcome.detail)
            ));
            break;
        }
    }
    test_hook::reach("seed-builds-ended");
    // A build cut at its bound took at least that long: the next one is sized on it.
    if ended.as_ref().is_err_and(|reason| reason != "cancelled")
        && started.elapsed() >= request.timeout
    {
        record_measure(&layout, started.elapsed());
    }
    let frozen = match freeze(&layout, &work) {
        Ok(frozen) => frozen,
        Err(reason) => return give_up(reason),
    };
    let built = frozen.join("target");
    // Cargo hard-links what it uplifts (only a packed macOS `.dSYM` is a link): a
    // symlink is refused, the unconfined clean-up of a clone never walks one.
    let linked = match crate::core::task_worker_seed_portable::first_symlink(&frozen) {
        Ok(None) => None,
        Ok(Some(link)) => Some(format!(
            "the build left a symlink in the seed target ({}): not used",
            link.display()
        )),
        Err(error) => Some(format!("the seed target cannot be checked: {error}")),
    };
    if let Err(reason) = ended {
        // A cancelled build's clean output stays warm for the next refresh, unused.
        if reason == "cancelled"
            && linked.is_none()
            && relocate_built(&layout, &built).is_ok()
            && publish(&layout, &built).is_ok()
        {
            remove_entry(&frozen);
            return failed(reason);
        }
        remove_entry(&frozen);
        if reason == "cancelled" {
            wipe(&layout);
            return failed(reason);
        }
        return give_up(reason);
    }
    if let Some(reason) = linked {
        remove_entry(&frozen);
        return give_up(reason);
    }
    // A build that rewrote a tracked file leaves a checkout that is not the commit.
    match drifted(request.repo, &layout) {
        Ok(changed) if changed.is_empty() => {}
        Ok(changed) => {
            remove_entry(&frozen);
            return give_up(format!(
                "the build changed tracked files of the seed checkout ({}): not used",
                changed.join(", ")
            ));
        }
        Err(error) => {
            remove_entry(&frozen);
            wipe(&layout);
            return failed(error);
        }
    }
    test_hook::reach("seed-checked");
    // KT-2244 — the build directory is gone once the target is kept. An IO
    // error says nothing of the commit: not recorded, the next refresh retries.
    if let Err(reason) = relocate_built(&layout, &built) {
        remove_entry(&frozen);
        wipe(&layout);
        return failed(reason);
    }
    let published = publish(&layout, &built);
    remove_entry(&frozen);
    if let Err(error) = published {
        return give_up(format!("the seed target cannot be kept: {error}"));
    }
    let build_ms = started.elapsed().as_millis() as u64;
    let state = SeedState {
        version: STATE_VERSION,
        branch: request.branch.to_string(),
        commit: commit.clone(),
        key,
        builds: inputs.builds.clone(),
        built_unix: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0),
        build_ms,
        relocation: RELOCATION,
    };
    if let Err(error) = write_json(&layout, &layout.state_path(), &state) {
        return failed(format!("the seed state cannot be written: {error}"));
    }
    let _ = std::fs::remove_file(layout.failed_path());
    record_measure(&layout, Duration::from_millis(build_ms));
    drop(lock);
    SeedRefresh::Built {
        commit,
        build_ms,
        rebuilt: true,
    }
}

/// Move the build directory out of its builds' write root, by its name in the
/// seed root (never followed), then clone its target into a fresh private
/// directory and remove the original: every check runs on new inodes, which no
/// descriptor a process the build left still holds can reach. `Err` when a
/// process replaced the directory with a link.
fn freeze(layout: &SeedLayout, work: &Path) -> Result<PathBuf, String> {
    let aside = layout.fresh(FROZEN_PREFIX);
    std::fs::rename(work, &aside)
        .map_err(|error| format!("the build directory cannot be moved out: {error}"))?;
    let real_dir = |path: &Path| std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir());
    let target = aside.join("target");
    if !real_dir(&aside) || (target.symlink_metadata().is_ok() && !real_dir(&target)) {
        remove_entry(&aside);
        return Err("the build directory was replaced by a link: not used".into());
    }
    let checked = layout.fresh(CHECKED_PREFIX);
    let copied = std::fs::create_dir(&checked).and_then(|()| {
        if target.symlink_metadata().is_err() {
            return Ok(());
        }
        match crate::core::task_worker_lane_warm::clone_tree(&target, &checked.join("target")) {
            Ok(()) => Ok(()),
            // bubblewrap ends every process of the build with its PID namespace:
            // none holds a file, so a file system that cannot clone keeps the tree.
            #[cfg(not(target_os = "macos"))]
            Err(_) => std::fs::rename(&target, checked.join("target")),
            #[cfg(target_os = "macos")]
            Err(error) => Err(error),
        }
    });
    remove_entry(&aside);
    if let Err(error) = copied {
        remove_entry(&checked);
        return Err(format!("the seed target cannot be copied out: {error}"));
    }
    Ok(checked)
}

/// Keep a checked copy of the target as the seed's, at a path no sandbox writes.
fn publish(layout: &SeedLayout, built: &Path) -> io::Result<()> {
    remove_entry(&layout.target);
    if built.symlink_metadata().is_err() {
        return Ok(());
    }
    std::fs::rename(built, &layout.target)
}

/// KT-2244 — make the checked copy `built` name the kept target, the path it is
/// about to be renamed to, wherever it names the build directory it was built
/// in or any other target. A copy a crash leaves is swept: never synced.
fn relocate_built(layout: &SeedLayout, built: &Path) -> Result<(), String> {
    relocate(&built.join("debug"), &layout.target, Durability::Throwaway)
        .map(|_| ())
        .map_err(|error| format!("the seed target's outputs cannot be relocated: {error}"))
}

/// KT-2244 — a kept target from before the fix names the build directory it was
/// built in (gone, or linked back by hand: a link [`sweep`] removed) or the
/// owner's target it was bootstrapped from. Rewritten once in place, under the
/// exclusive lock, then the state says so. `Err` when it cannot be: the caller
/// drops the seed.
fn relocate_kept(layout: &SeedLayout, state: SeedState) -> Result<(), String> {
    if state.relocation >= RELOCATION {
        return Ok(());
    }
    match crate::core::task_worker_seed_portable::first_symlink(&layout.target) {
        Ok(None) => {}
        Ok(Some(link)) => {
            return Err(format!(
                "the kept target holds a symlink ({})",
                link.display()
            ))
        }
        Err(error) => return Err(format!("the kept target cannot be checked: {error}")),
    }
    let report = relocate(
        &layout.target.join("debug"),
        &layout.target,
        Durability::Synced,
    )
    .map_err(|error| format!("the kept target's outputs cannot be relocated: {error}"))?;
    if !report.is_empty() {
        tracing::info!(
            seed = %layout.root.display(),
            files = report.files,
            dropped = report.dropped,
            "kept seed target relocated from {:?}",
            report.from
        );
    }
    let state = SeedState {
        relocation: RELOCATION,
        ..state
    };
    write_json(layout, &layout.state_path(), &state)
        .map_err(|error| format!("the seed state cannot be written: {error}"))
}

/// KT-2244 — every live seed of `repo` that no refresh or lane holds: what
/// earlier refreshes left in its root goes (a build directory, or a link made
/// by hand at its path), and a kept target from before the fix is relocated
/// once. A seed that cannot be relocated is dropped until its next refresh.
/// Returns the seeds relocated now. A lane cloned before the fix may still
/// name a link this removes: its next warm-up relocates it
/// (`task_worker_lane_warm::relocate_present`). A lane in a review round runs
/// no warm-up: every build of such a unit in it fails until that lane's next
/// warm-up, or until its worker runs `cargo clean -p <package>` for the unit.
pub(crate) fn repair_all(repo: &Path) -> Vec<PathBuf> {
    let mut repaired = Vec::new();
    for dir in seed_dirs(repo).into_iter().filter(|dir| !dir.gone) {
        let layout = SeedLayout::at(dir.root);
        let held = lock(&layout, true, BRIEF_LOCK_WAIT, &CancellationToken::new());
        let Ok(Some(_held)) = held else {
            continue;
        };
        sweep(&layout);
        let Some(state) = read_state(&layout).filter(|state| state.relocation < RELOCATION) else {
            continue;
        };
        if !layout.target.join("debug").is_dir() {
            continue;
        }
        match relocate_kept(&layout, state) {
            Ok(()) => repaired.push(layout.root),
            Err(reason) => {
                tracing::warn!(seed = %layout.root.display(), "seed dropped: {reason}");
                discard(&layout);
            }
        }
    }
    repaired
}

/// The builds read the checkout and cannot write it: a build script that writes
/// into its sources fails here, and says why.
fn read_only_hint(detail: &str) -> &'static str {
    let denied = [
        "Operation not permitted",
        "Read-only file system",
        "Permission denied",
    ];
    if denied.iter().any(|marker| detail.contains(marker)) {
        " (the seed's checkout is read-only to its builds: a build script that writes \
         into its sources fails the seed)"
    } else {
        ""
    }
}

/// The lane sandbox profile, with this refresh's build directory as the only
/// write root: the checkout (written by git alone), the kept target, state,
/// index and lock stay Kronn's.
fn seed_policy(work: &Path) -> SandboxPolicy {
    SandboxPolicy {
        write_roots: vec![work.to_path_buf()],
        temp_dir: work.join("tmp"),
        docker_socket: None,
        hidden: Vec::new(),
        read_only: Vec::new(),
        read_only_git_under: Vec::new(),
    }
}

/// Make the seed unusable until its next refresh (which rebuilds and checks it):
/// safe under a shared lock, since only the state is removed.
pub fn discard(layout: &SeedLayout) {
    let _ = std::fs::remove_file(layout.state_path());
}

/// A refused seed keeps no target and no state (the kept target is no sandbox's
/// write root, so it is removed by its path).
fn wipe(layout: &SeedLayout) {
    let _ = std::fs::remove_file(layout.state_path());
    remove_entry(&layout.target);
}

/// Does a cargo command write anywhere but `target/debug` (another profile, a
/// target triple, another target directory)?
fn leaves_debug(args: &[String]) -> bool {
    let mut words = args.iter().map(String::as_str);
    while let Some(word) = words.next() {
        let profile = match word {
            "--release" | "-r" | "--target" | "--target-dir" => return true,
            "--profile" => words.next(),
            _ => word.strip_prefix("--profile="),
        };
        if word.starts_with("--target=") || word.starts_with("--target-dir=") {
            return true;
        }
        if profile.is_some_and(|name| !matches!(name, "dev" | "test")) {
            return true;
        }
    }
    false
}

fn record_failure(layout: &SeedLayout, commit: &str, key: &str, reason: &str) {
    let failure = SeedFailure {
        commit: commit.to_string(),
        key: key.to_string(),
        reason: reason.to_string(),
    };
    if let Err(error) = write_json(layout, &layout.failed_path(), &failure) {
        tracing::warn!(seed = %layout.root.display(), "seed failure not recorded: {error}");
    }
}

/// KT-2260 — how long a refresh of the seed at `layout` may build: half again
/// the longest build it measured, at most [`MAX_BUILD_BOUND`]; before any
/// measure, [`DEFAULT_BUILD_BOUND`].
pub(crate) fn build_bound(layout: &SeedLayout) -> Duration {
    bound_for(read_json::<SeedMeasure>(&layout.root.join(MEASURE_FILE)).map(|m| m.longest_build_ms))
}

/// [`build_bound`] of a seed whose longest build took `measured_ms`.
pub(crate) fn bound_for(measured_ms: Option<u64>) -> Duration {
    match measured_ms.filter(|ms| *ms > 0) {
        Some(ms) => Duration::from_millis(ms.saturating_mul(3) / 2).min(MAX_BUILD_BOUND),
        None => DEFAULT_BUILD_BOUND,
    }
}

/// The longest, not the last: an integration that changes no compiled file
/// rebuilds in seconds, and the next real rebuild must not be cut at 1.5× that.
pub(crate) fn record_measure(layout: &SeedLayout, build: Duration) {
    let path = layout.root.join(MEASURE_FILE);
    let ms = u64::try_from(build.as_millis()).unwrap_or(u64::MAX);
    if read_json::<SeedMeasure>(&path).is_some_and(|measure| measure.longest_build_ms >= ms) {
        return;
    }
    let measure = SeedMeasure {
        longest_build_ms: ms,
    };
    if let Err(error) = write_json(layout, &path, &measure) {
        tracing::warn!(seed = %layout.root.display(), "seed build time not recorded: {error}");
    }
}

fn lock_file(layout: &SeedLayout) -> io::Result<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(layout.root.join(LOCK_FILE))
}

/// The seed's lock, waiting at most `wait` and never past a cancel: `None` when
/// it stayed held.
fn lock(
    layout: &SeedLayout,
    exclusive: bool,
    wait: Duration,
    cancel: &CancellationToken,
) -> io::Result<Option<std::fs::File>> {
    let path = layout.root.join(LOCK_FILE);
    let mut file = lock_file(layout)?;
    let deadline = Instant::now() + wait;
    let contended = fs2::lock_contended_error().raw_os_error();
    loop {
        let taken = if exclusive {
            FileExt::try_lock_exclusive(&file)
        } else {
            FileExt::try_lock_shared(&file)
        };
        match taken {
            Ok(()) if is_file_at(&file, &path) => return Ok(Some(file)),
            // Removed while this waited: the lock taken is no longer the seed's.
            Ok(()) if !path.exists() => return Ok(None),
            Ok(()) => {
                file = lock_file(layout)?;
                continue;
            }
            Err(error) if error.raw_os_error() == contended => {}
            Err(error) => return Err(error),
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if cancel.is_cancelled() || left.is_zero() {
            return Ok(None);
        }
        std::thread::sleep(LOCK_POLL.min(left));
    }
}

#[cfg(unix)]
fn is_file_at(file: &std::fs::File, path: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (file.metadata(), std::fs::metadata(path)) {
        (Ok(held), Ok(current)) => held.dev() == current.dev() && held.ino() == current.ino(),
        _ => false,
    }
}

#[cfg(not(unix))]
fn is_file_at(_file: &std::fs::File, path: &Path) -> bool {
    path.exists()
}

/// Wait, at most `wait` and never past a cancel, until no refresh or clone
/// holds the seed; `false` when one still does. Holds nothing on return.
pub(crate) fn wait_free(
    layout: &SeedLayout,
    wait: Duration,
    cancel: &CancellationToken,
) -> io::Result<bool> {
    if !layout.root.join(LOCK_FILE).exists() {
        return Ok(true);
    }
    Ok(lock(layout, true, wait, cancel)?.is_some())
}

/// The seed's lock, shared: held while a lane clones it, so no refresh rewrites
/// it. `None` when a refresh kept it past `wait`.
pub fn lock_shared(
    layout: &SeedLayout,
    wait: Duration,
    cancel: &CancellationToken,
) -> io::Result<Option<std::fs::File>> {
    lock(layout, false, wait, cancel)
}

fn write_json<T: Serialize>(layout: &SeedLayout, path: &Path, value: &T) -> io::Result<()> {
    let staging = layout.root.join(".write.tmp");
    std::fs::write(
        &staging,
        serde_json::to_vec(value).map_err(io::Error::other)?,
    )?;
    std::fs::rename(staging, path)
}

/// `git` on the seed checkout, through its private index and the repository's
/// object store: Kronn's own tree, never a worker's. The tip's `.gitattributes`
/// selects no filter or driver: every one the configuration declares is off.
fn seed_git(repo: &Path, common: &str, layout: &SeedLayout) -> Result<Command, String> {
    // lane-git-allow: Kronn's seed checkout and the registered repository's objects.
    let mut command = crate::core::cmd::agent_touched_git_cmd(repo)
        .ok_or("the repository's git configuration cannot be read in time")?;
    // Git for Windows cannot lock an index named with a verbatim prefix.
    // Keep the original paths for filesystem operations and the child's cwd.
    use crate::core::lane_git::without_verbatim_prefix as git_path;
    command
        .arg(format!("--git-dir={}", git_path(common.into()).display()))
        .arg(format!(
            "--work-tree={}",
            git_path(layout.checkout.clone()).display()
        ))
        .env("GIT_INDEX_FILE", git_path(layout.root.join(INDEX_FILE)))
        .current_dir(&layout.root);
    Ok(command)
}

fn common_dir(repo: &Path) -> Result<String, String> {
    let mut command = repo_git(repo);
    command.args(["rev-parse", "--path-format=absolute", "--git-common-dir"]);
    output_line(command, "rev-parse")
}

fn run_seed_git(
    repo: &Path,
    common: &str,
    layout: &SeedLayout,
    args: &[&str],
) -> Result<Vec<u8>, String> {
    let mut command = seed_git(repo, common, layout)?;
    command.args(args);
    let output = crate::core::lane_git::snapshot::bounded_output(command, args[0])?;
    if !output.status.success() {
        return Err(format!(
            "the seed checkout cannot be written (git {}): {}",
            args[0],
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(output.stdout)
}

fn nul_separated(bytes: &[u8]) -> Vec<String> {
    bytes
        .split(|byte| *byte == 0)
        .filter(|name| !name.is_empty())
        .map(|name| String::from_utf8_lossy(name).into_owned())
        .collect()
}

/// The tracked files of the seed checkout that differ from its index.
fn dirty_files(repo: &Path, common: &str, layout: &SeedLayout) -> Result<Vec<String>, String> {
    // Exits 1 when it refreshed nothing clean: only the listing below decides.
    let mut refresh = seed_git(repo, common, layout)?;
    refresh.args(["update-index", "-q", "--refresh"]);
    let _ = crate::core::lane_git::snapshot::bounded_output(refresh, "update-index");
    run_seed_git(repo, common, layout, &["diff-files", "--name-only", "-z"])
        .map(|out| nul_separated(&out))
}

/// Write the tree of `commit` into the seed checkout through a private index:
/// unchanged files keep their mtime, so the seed rebuilds only what changed.
/// What an earlier build left (untracked files, a rewritten tracked one) goes.
fn check_out(repo: &Path, layout: &SeedLayout, commit: &str) -> Result<(), String> {
    let common = common_dir(repo)?;
    std::fs::create_dir_all(&layout.checkout)
        .map_err(|error| format!("cannot create {}: {error}", layout.checkout.display()))?;
    // `--reset -u` also rewrites a tracked file an earlier build changed.
    run_seed_git(
        repo,
        &common,
        layout,
        &["read-tree", "-u", "--reset", commit],
    )?;
    run_seed_git(repo, &common, layout, &["clean", "-ffdxq"])?;
    Ok(())
}

/// The tracked files the build changed, after a refresh of the index stat.
fn drifted(repo: &Path, layout: &SeedLayout) -> Result<Vec<String>, String> {
    dirty_files(repo, &common_dir(repo)?, layout)
}

/// The symlinks of `commit` that resolve outside the seed checkout, or do not
/// resolve at all.
fn links_leaving(repo: &Path, layout: &SeedLayout, commit: &str) -> Result<Vec<String>, String> {
    let mut command = repo_git(repo);
    command.args(["ls-tree", "-r", "-z", "--full-tree", commit]);
    let output = crate::core::lane_git::snapshot::bounded_output(command, "ls-tree")?;
    if !output.status.success() {
        return Err(format!(
            "git ls-tree failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let root = layout
        .checkout
        .canonicalize()
        .map_err(|error| format!("cannot resolve {}: {error}", layout.checkout.display()))?;
    Ok(nul_separated(&output.stdout)
        .into_iter()
        .filter_map(|entry| {
            let (meta, path) = entry.split_once('\t')?;
            meta.starts_with("120000 ").then(|| path.to_string())
        })
        .filter(|path| {
            !layout
                .checkout
                .join(path)
                .canonicalize()
                .is_ok_and(|real| real.starts_with(&root))
        })
        .collect())
}

/// The first build of a seed starts from a clone of an existing warm target,
/// minus every unit that names the checkout it was built in. `target` is in the
/// fresh build directory, before any build ran there.
fn bootstrap(target: &Path, source_target: &Path, built_in: &Path) {
    let destination = target.join("debug");
    let source = source_target.join("debug");
    if !source.is_dir() {
        return;
    }
    if let Err(error) = std::fs::create_dir_all(target) {
        tracing::warn!(seed = %target.display(), "seed target not created: {error}");
        return;
    }
    let lock = match crate::core::seed_prune::prune_and_lock_shared(&source, None) {
        Ok((lock, _)) => lock,
        Err(reason) => {
            tracing::info!(seed = %target.display(), "seed not bootstrapped: {reason}");
            return;
        }
    };
    let cloned = crate::core::task_worker_lane_warm::clone_tree(&source, &destination);
    lock.unlock();
    test_hook::reach("seed-bootstrap-cloned");
    if let Err(error) = cloned {
        tracing::info!(seed = %target.display(), "seed not bootstrapped: {error}");
        remove_entry(&destination);
        return;
    }
    // The owner's target is not the seed's to trust: a symlink in it is not taken.
    let dropped = match crate::core::task_worker_seed_portable::first_symlink(&destination) {
        Ok(None) => crate::core::task_worker_seed_portable::drop_foreign_units(
            &destination,
            built_in,
            &[source],
        )
        // KT-2244 — its outputs name the owner's target, which the owner rebuilds.
        .and_then(|_| relocate(&destination, target, Durability::Throwaway)),
        Ok(Some(link)) => Err(io::Error::other(format!(
            "it holds a symlink ({})",
            link.display()
        ))),
        Err(error) => Err(error),
    };
    if let Err(error) = dropped {
        tracing::warn!(seed = %target.display(), "bootstrap discarded: {error}");
        remove_entry(&destination);
    }
}

/// The lock files the builds read: the nearest `Cargo.lock` above each manifest.
fn lock_dirs(checkout: &Path, builds: &[PlannedBuild]) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for build in builds {
        let manifest_dir = build
            .args
            .iter()
            .position(|arg| arg == "--manifest-path")
            .and_then(|index| build.args.get(index + 1))
            .and_then(|path| checkout.join(path).parent().map(Path::to_path_buf))
            .unwrap_or_else(|| checkout.to_path_buf());
        let found = manifest_dir
            .ancestors()
            .take_while(|dir| dir.starts_with(checkout))
            .find(|dir| dir.join("Cargo.lock").is_file())
            .map(Path::to_path_buf);
        if let Some(dir) = found.filter(|dir| !dirs.contains(dir)) {
            dirs.push(dir);
        }
    }
    dirs
}

/// The tracked files of `worktree` when it is clean at `commit`, for
/// [`crate::core::task_worker_seed_portable::align_mtimes`]; `None` otherwise
/// (a file that may differ from the seed's must keep its newer mtime).
pub fn clean_tracked_files(worktree: &Path, commit: &str) -> Option<Vec<PathBuf>> {
    if head_of(worktree).ok()? != commit {
        return None;
    }
    let mut status = crate::core::lane_git::git(worktree).ok()?;
    status.args([
        "status",
        "--porcelain=v1",
        "--untracked-files=no",
        "--ignore-submodules=none",
    ]);
    if !output_line(status, "status").ok()?.is_empty() {
        return None;
    }
    let mut listing = crate::core::lane_git::git(worktree).ok()?;
    listing.args(["ls-files", "-z"]);
    let output = crate::core::lane_git::snapshot::bounded_output(listing, "ls-files").ok()?;
    output.status.success().then(|| {
        nul_separated(&output.stdout)
            .into_iter()
            .map(PathBuf::from)
            .collect()
    })
}

/// The files of `worktree` git does not track (ignored ones too): what the lane
/// holds and the seed checkout never had. `None` past `cap` entries.
pub fn untracked_files(worktree: &Path, cap: usize) -> Option<Vec<PathBuf>> {
    let mut listing = crate::core::lane_git::git(worktree).ok()?;
    listing.args(["ls-files", "-z", "--others"]);
    let output = crate::core::lane_git::snapshot::bounded_output(listing, "ls-files").ok()?;
    if !output.status.success() {
        return None;
    }
    let files = nul_separated(&output.stdout);
    (files.len() <= cap).then(|| files.into_iter().map(PathBuf::from).collect())
}

/// One seed directory of a repository, for the disk tools.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedDir {
    pub root: PathBuf,
    pub branch: Option<String>,
    /// Its branch no longer exists (or it never said which).
    pub gone: bool,
}

/// The seeds of `repo`, each with whether its branch is gone.
pub fn seed_dirs(repo: &Path) -> Vec<SeedDir> {
    let Ok(entries) = std::fs::read_dir(seeds_dir(repo)) else {
        return Vec::new();
    };
    let mut dirs: Vec<SeedDir> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| {
            let root = entry.path();
            let branch = std::fs::read_to_string(root.join(BRANCH_FILE)).ok();
            let gone = branch
                .as_deref()
                .is_none_or(|branch| branch_tip(repo, branch).is_err());
            SeedDir { root, branch, gone }
        })
        .collect();
    dirs.sort_by(|left, right| left.root.cmp(&right.root));
    dirs
}

/// Remove the seed at `root` of `repo` when its branch is gone and no refresh or
/// clone holds it; else why not.
pub fn remove_gone(repo: &Path, root: &Path) -> Result<(), String> {
    let dir = seed_dirs(repo)
        .into_iter()
        .find(|dir| dir.root == root)
        .ok_or("not an integration seed of this project")?;
    if !dir.gone {
        return Err(format!(
            "the integration seed of {} is live: it goes when its branch is gone",
            dir.branch.unwrap_or_default()
        ));
    }
    let layout = SeedLayout::at(dir.root.clone());
    let held = lock(&layout, true, BRIEF_LOCK_WAIT, &CancellationToken::new())
        .map_err(|error| format!("the seed lock cannot be taken: {error}"))?;
    let Some(held) = held else {
        return Err("a refresh or a lane holds the seed: kept".into());
    };
    // Moved aside first: a locker waiting on the old file sees it gone, none reopens it.
    let removing = removing_path(&dir.root);
    let moved = std::fs::rename(&dir.root, &removing);
    drop(held);
    moved.map_err(|error| format!("cannot remove {}: {error}", dir.root.display()))?;
    std::fs::remove_dir_all(&removing)
        .map_err(|error| format!("cannot remove {}: {error}", removing.display()))
}

fn removing_path(root: &Path) -> PathBuf {
    let name = root.file_name().unwrap_or_default().to_string_lossy();
    root.with_file_name(format!(".{name}{REMOVING_SUFFIX}"))
}

/// Remove the seeds whose branch is gone, unless one is in use (its lock held).
/// Returns the directories removed.
pub(crate) fn prune_gone(repo: &Path) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    // What an interrupted removal left.
    for entry in std::fs::read_dir(seeds_dir(repo))
        .into_iter()
        .flatten()
        .flatten()
    {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && name.ends_with(REMOVING_SUFFIX) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    for dir in seed_dirs(repo).into_iter().filter(|dir| dir.gone) {
        match remove_gone(repo, &dir.root) {
            Ok(()) => removed.push(dir.root),
            Err(error) => {
                tracing::info!(seed = %dir.root.display(), "seed of a gone branch kept: {error}")
            }
        }
    }
    removed
}

#[cfg(test)]
#[path = "integration_seed_test.rs"]
mod tests;
