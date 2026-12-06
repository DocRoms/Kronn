//! KT-1246 — what a task worker needs to build and test inside its own lane.
//!
//! A *lane* is one managed task worktree plus the few places outside it that
//! its toolchain legitimately writes: a private Cargo target directory (outside
//! `backend/`, which the dev backend's file watcher restarts on) and a private
//! `CARGO_HOME`. Everything here is runtime-agnostic — Claude's sandbox policy
//! (`agents::runner::claude_task_worker_settings`) and its launch environment
//! consume it, and another runtime can reuse the same provisioning and the same
//! smoke check without a line of Claude-specific code.
//!
//! Nothing here widens the network: dependencies are reused read-only from the
//! main checkout and from the host's caches, and Cargo is told to stay offline.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::core::background_priority::Priority;

/// Where the worker's tests keep their Kronn state, so they never touch the
/// operator's real data directory.
pub const KRONN_DATA_DIR_ENV: &str = "KRONN_DATA_DIR";
/// The lane's private Cargo target directory.
pub const CARGO_TARGET_DIR_ENV: &str = "CARGO_TARGET_DIR";
/// Cargo never reaches a registry from a worker (supply chain).
pub const CARGO_NET_OFFLINE_ENV: &str = "CARGO_NET_OFFLINE";
/// The lane's Cargo home. By default the host's own, which the sandbox only
/// reads: Cargo fingerprints a registry crate by the absolute path of its
/// sources, so a lane under another `CARGO_HOME` can never reuse a warm target
/// and recompiles every dependency (KT-1250, measured). With
/// [`PRIVATE_CARGO_HOME_ENV`] set it is the lane's private home instead: lock
/// files land there, the registry is linked, credentials never are.
pub const CARGO_HOME_ENV: &str = "CARGO_HOME";
/// Set to `1`/`true` to give every lane the private `CARGO_HOME` of KT-1246
/// instead of the host's. A warm target is then reusable by no other lane (nor
/// by the main checkout's), so seeding is skipped.
pub const PRIVATE_CARGO_HOME_ENV: &str = "KRONN_WORKER_PRIVATE_CARGO_HOME";
/// Caps one worker's compilation (KT-1250); the host-wide cap on concurrently
/// compiling workers is `core::task_worker_lane_warm`.
pub const CARGO_BUILD_JOBS_ENV: &str = "CARGO_BUILD_JOBS";
/// Threads of one `cargo test` binary (KT-1634). Unset, each binary runs one
/// thread per logical CPU, whatever [`CARGO_BUILD_JOBS`](CARGO_BUILD_JOBS_ENV) says.
pub const RUST_TEST_THREADS_ENV: &str = "RUST_TEST_THREADS";
/// `cargo nextest`'s own thread count: nextest ignores `RUST_TEST_THREADS`.
pub const NEXTEST_TEST_THREADS_ENV: &str = "NEXTEST_TEST_THREADS";
/// Vitest's worker cap, read by its config resolution (vitest 4).
pub const VITEST_MAX_WORKERS_ENV: &str = "VITEST_MAX_WORKERS";
/// The port a Kronn backend started by the worker listens on (never the host's).
pub const KRONN_PORT_ENV: &str = "KRONN_PORT";
/// Where the worker's Vite proxies `/api`: its own backend. Never
/// `KRONN_BACKEND_URL`, which is the address the worker's MCP bridge uses to
/// reach the host Kronn.
pub const VITE_BACKEND_URL_ENV: &str = "KRONN_VITE_BACKEND_URL";
/// The worker's Vite (and Playwright) port.
pub const VITE_DEV_PORT_ENV: &str = "VITE_DEV_PORT";
/// Vite's cache: the linked node_modules is read-only to the worker.
pub const VITE_CACHE_DIR_ENV: &str = "VITE_CACHE_DIR";
/// Playwright's Chromium runs single-process: the sandbox denies its rendezvous.
pub const E2E_CHROMIUM_SINGLE_PROCESS_ENV: &str = "KRONN_E2E_CHROMIUM_SINGLE_PROCESS";
/// KT-1742 — the C compiler flags the `cc` crate (and so `aws-lc-sys`,
/// `libsqlite3-sys`, …) reads for a macOS target, one variable per Apple
/// architecture. They are target-scoped, never a plain `CFLAGS`: `cc` reads them
/// first, and they reach no Linux or Windows build.
pub const MACOS_TARGET_CFLAGS_ENV: [&str; 2] =
    ["CFLAGS_aarch64_apple_darwin", "CFLAGS_x86_64_apple_darwin"];
/// KT-1736 — keep Apple clang's intermediate files next to the object file.
///
/// A `.S` source is compiled in two jobs (preprocess, then assemble) and the
/// driver hands the first one a temporary file in the per-user Darwin temp
/// directory (`confstr(_CS_DARWIN_USER_TEMP_DIR)`, `/private/var/folders/…/T`),
/// not in `TMPDIR`. The OS sandbox of a lane grants no such directory, so the
/// driver dies with `unable to make temporary file: Operation not permitted`
/// and `aws-lc-sys` (its aarch64 assembly sources are `.S` files) cannot be
/// built — which is what failed every lane warm-up of 2026-11-12. With
/// `-save-temps=obj` the
/// intermediate file is written beside the `.o`, inside the lane's own target,
/// and the profile stays as narrow as it was.
pub const CLANG_KEEP_TEMPS_IN_OBJ_DIR: &str = "-save-temps=obj";
/// Lane ports live in `[LANE_PORT_BASE, LANE_PORT_BASE + 2 * LANE_PORT_SLOTS)`,
/// away from the host's Kronn (3140) and Vite (5173).
const LANE_PORT_BASE: u16 = 20_000;
const LANE_PORT_SLOTS: u16 = 15_000;

/// `task_execution_events.action` under which the capability record is journalled.
pub const TOOLCHAIN_EVENT_ACTION: &str = "toolchain_capabilities";

/// What the main checkout's local Git exclude learns so lane targets
/// (`<repo>/target/wt-<lane>`) are never untracked files of the checkout.
const LANE_TARGET_EXCLUDE: &str = "/target/wt-*/";

/// Prefix of a lane's directory under `<repo>/target`: the name the cleanup
/// (KT-1256) recognises a lane target by, so it must stay in step with
/// [`LANE_TARGET_EXCLUDE`].
pub const LANE_TARGET_PREFIX: &str = "wt-";

const FRONTEND_DEPS_EXCLUDE: &str = "/frontend/node_modules";

/// Sub-directory of the worktree holding the frontend's `package.json`.
const FRONTEND_DIR: &str = "frontend";
const NODE_MODULES: &str = "node_modules";
/// Written into a lane's layered `node_modules`, so a later launch knows the
/// directory is Kronn's to keep in step rather than the worker's own.
const LAYER_MARKER: &str = ".kronn-lane-layer";
/// What a tool writes inside `node_modules` while it runs (Vite's config
/// bundle and cache): never linked, so it lands in the lane.
const NODE_MODULES_LANE_OWNED: [&str; 3] = [".vite-temp", ".vite", ".cache"];

const NEXTEST_TIMEOUT: Duration = Duration::from_secs(20);
const OFFLINE_FETCH_TIMEOUT: Duration = Duration::from_secs(90);
const VITEST_TIMEOUT: Duration = Duration::from_secs(20);
const VITEST_CONFIG_TIMEOUT: Duration = Duration::from_secs(60);
/// A file filter no test file matches: the run loads the config, finds nothing.
const VITEST_CONFIG_PROBE_FILTER: &str = "kronn-lane-config-probe-no-such-test";
/// What a failed probe's reason keeps of the command's output.
const PROBE_DETAIL_BYTES: usize = 300;
/// KT-2226 — how long a probe's output is waited for once the probe ended: a
/// process it left in another session can keep the pipes open for ever.
const PROBE_DRAIN_GRACE: Duration = Duration::from_secs(5);
/// KT-1736 — how many error lines a failed probe keeps from the START of its
/// output. The last [`PROBE_DETAIL_BYTES`] of a `cargo` build are its epilogue
/// (`warning: build failed, waiting for other jobs`); the compiler's own message
/// is far above them.
const PROBE_FIRST_ERROR_LINES: usize = 8;
/// A kept error line is clipped to this many characters (a `cc` command line is
/// several kilobytes; its end names the file that failed).
const PROBE_ERROR_LINE_CHARS: usize = 400;
/// The longest line the scanner buffers; the rest of a longer one is dropped.
const PROBE_SCANNED_LINE_BYTES: usize = 16 * 1024;

/// The parallelism of every build and test tool the project uses, bounded by
/// one `jobs` budget (KT-1634): Cargo's compilation, each Rust test binary
/// (plain and nextest), and Vitest's workers.
///
/// `MAKEFLAGS=-jN` is deliberately absent: `-j` changes what a Makefile that is
/// not parallel-safe does (docker or iso targets run through `make`), so unlike
/// a thread count it is not a pure throttle. Kronn neither sets nor forwards it:
/// a project that wants parallel `make` puts `-j` in its own Makefile or scripts.
pub fn build_budget_env(jobs: u32) -> Vec<(&'static str, OsString)> {
    let jobs = jobs.max(1).to_string();
    vec![
        (CARGO_BUILD_JOBS_ENV, OsString::from(&jobs)),
        (RUST_TEST_THREADS_ENV, OsString::from(&jobs)),
        (NEXTEST_TEST_THREADS_ENV, OsString::from(&jobs)),
        (VITEST_MAX_WORKERS_ENV, OsString::from(&jobs)),
    ]
}

/// The detected C flags of a lane build on a host of the given family (KT-1736):
/// the flag of [`CLANG_KEEP_TEMPS_IN_OBJ_DIR`] on macOS, nothing elsewhere.
///
/// KT-1742 — set under the target-scoped names of [`MACOS_TARGET_CFLAGS_ENV`].
/// `cc` puts the value it read into the build script's fingerprint, so a lane
/// seeded from the project's main-checkout `target/debug` reuses the seed's
/// `aws-lc-sys`, `libsqlite3-sys` and their dependents only if that seed was
/// built with the same value; Kronn builds the seed that way before cloning it
/// (`core::task_worker_seed_align`, kronn-lanes). With a plain `CFLAGS` set by the
/// lane alone, every `cc` crate of an unflagged seed was rebuilt, the warm-up ran
/// into its bound and left no marker. This is the DEFAULT of a project that
/// builds C through `cc`; the owner's settings can replace it
/// ([`crate::core::task_worker_lane_settings`]).
pub fn compiler_temp_env_for(macos: bool) -> Vec<(&'static str, OsString)> {
    if macos {
        MACOS_TARGET_CFLAGS_ENV
            .into_iter()
            .map(|name| (name, OsString::from(CLANG_KEEP_TEMPS_IN_OBJ_DIR)))
            .collect()
    } else {
        Vec::new()
    }
}

/// [`build_budget_env`] with the host's budget
/// ([`crate::core::task_worker_lane_settings::worker_build_jobs`]).
pub fn host_build_budget_env() -> Vec<(&'static str, OsString)> {
    build_budget_env(crate::core::task_worker_lane_settings::worker_build_jobs())
}

/// Whether `dir` is a linked Git worktree: its `.git` is a file whose `gitdir:`
/// line points at `<common git dir>/worktrees/<name>`. A main checkout has a
/// `.git` directory; a submodule (`.git/modules/<name>`) and a clone made with
/// `--separate-git-dir` also have a `.git` file, but are not worktrees.
pub fn is_linked_worktree(dir: &Path) -> bool {
    let Ok(pointer) = std::fs::read_to_string(dir.join(".git")) else {
        return false;
    };
    let Some(gitdir) = pointer
        .lines()
        .find_map(|line| line.trim().strip_prefix("gitdir:"))
        .map(str::trim)
        .filter(|gitdir| !gitdir.is_empty())
    else {
        return false;
    };
    // Only the entry's name and its parent are looked at, so a relative
    // `gitdir` needs no resolution.
    Path::new(gitdir)
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|parent| parent == "worktrees")
}

/// What an agent process gets for one budget variable: nothing when the launch
/// already carries it, else the operator's own value (the child's environment
/// is built from an allow-list, so it would otherwise be lost), else the budget.
fn budget_value(
    command: &std::process::Command,
    name: &str,
    budgeted: OsString,
    operator: &dyn Fn(&str) -> Option<OsString>,
) -> Option<OsString> {
    let carried = command
        .get_envs()
        .any(|(carried, value)| carried == name && value.is_some());
    if carried {
        return None;
    }
    Some(
        operator(name)
            .filter(|value| !value.is_empty())
            .unwrap_or(budgeted),
    )
}

/// Bound the build and test parallelism of an agent process working in
/// `work_dir` (KT-1634). Every agent Kronn starts on a project worktree gets
/// it, not only a task worker with a lane: a reviewer or a fix agent running
/// the project's tests there loads the host just as much. An agent outside a
/// worktree (a discussion on the main checkout) is left alone.
pub fn apply_build_budget(command: &mut std::process::Command, work_dir: &Path) {
    apply_build_budget_with(
        command,
        work_dir,
        host_build_budget_env(),
        &crate::core::child_env::parent_var,
    );
}

/// [`apply_build_budget`] with the budget and the operator's environment
/// injected. A name the command already carries, or the operator set, wins.
pub fn apply_build_budget_with(
    command: &mut std::process::Command,
    work_dir: &Path,
    budget: Vec<(&'static str, OsString)>,
    operator: &dyn Fn(&str) -> Option<OsString>,
) {
    if !is_linked_worktree(work_dir) {
        return;
    }
    for (name, budgeted) in budget {
        if let Some(value) = budget_value(command, name, budgeted, operator) {
            command.env(name, value);
        }
    }
}

/// One task worktree and the lane-private locations derived from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerLane {
    /// Path-safe lane id: the worktree directory name without its `task-` prefix.
    pub name: String,
    pub worktree: PathBuf,
    /// The checkout that owns the worktree (`<repo>/.kronn/worktrees/<name>`),
    /// when the worktree follows the managed layout.
    pub main_checkout: Option<PathBuf>,
    pub cargo_target_dir: PathBuf,
    pub cargo_home: PathBuf,
    pub data_dir: PathBuf,
}

impl WorkerLane {
    /// The lane of an absolute (canonical) worktree path. A managed worktree
    /// gets `<repo>/target/wt-<lane>`; any other directory keeps its target
    /// inside itself, so the lane is still private and still writable.
    pub fn for_worktree(worktree: &Path) -> Result<Self, String> {
        if !worktree.is_absolute() {
            return Err(format!(
                "task worker lane needs an absolute worktree path, got {}",
                worktree.display()
            ));
        }
        let dir_name = worktree
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                format!(
                    "task worker lane cannot be derived from {}",
                    worktree.display()
                )
            })?;
        // The id becomes a path segment of a directory Kronn creates and the
        // sandbox then trusts: only plain characters survive.
        let sanitized: String = dir_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let name = sanitized
            .strip_prefix("task-")
            .filter(|rest| !rest.is_empty())
            .unwrap_or(&sanitized)
            .to_string();
        let main_checkout = worktree
            .parent()
            .filter(|parent| parent.file_name().is_some_and(|n| n == "worktrees"))
            .and_then(Path::parent)
            .filter(|parent| parent.file_name().is_some_and(|n| n == ".kronn"))
            .and_then(Path::parent)
            .map(Path::to_path_buf);
        let cargo_target_dir = match &main_checkout {
            Some(root) => root
                .join("target")
                .join(format!("{LANE_TARGET_PREFIX}{name}")),
            None => worktree.join(".kronn").join("target"),
        };
        Ok(Self {
            cargo_home: cargo_target_dir.join(".kronn-cargo-home"),
            data_dir: worktree.join(".kronn").join("data"),
            cargo_target_dir,
            main_checkout,
            worktree: worktree.to_path_buf(),
            name,
        })
    }

    /// Directories the worker may write: its worktree and, when it lives
    /// outside it, the lane's Cargo target (the private `CARGO_HOME`, when one
    /// is used, is inside). The host's own `CARGO_HOME` is never writable.
    pub fn write_roots(&self) -> Vec<PathBuf> {
        let mut roots = vec![self.worktree.clone()];
        if !self.cargo_target_dir.starts_with(&self.worktree) {
            roots.push(self.cargo_target_dir.clone());
        }
        roots
    }

    /// KT-2131 — the directory `dir` of one of the lane's write roots, opened
    /// from that root's parent (no write root) without following a link on the
    /// way, and created there when `create`: a link the worker planted is never
    /// a way out for what Kronn writes, unconfined, into the lane.
    #[cfg(unix)]
    pub fn open_in_write_root(
        &self,
        dir: &Path,
        create: bool,
    ) -> std::io::Result<Option<crate::core::rooted_fd::Dir>> {
        let outside = || {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("{} is in no write root of the lane", dir.display()),
            )
        };
        let root = self
            .write_roots()
            .into_iter()
            .filter(|root| dir.starts_with(root))
            // The outermost: its parent is inside no other write root.
            .min_by_key(|root| root.components().count())
            .ok_or_else(outside)?;
        let anchor = root.parent().ok_or_else(outside)?;
        let below = dir.strip_prefix(anchor).map_err(|_| outside())?;
        crate::core::rooted_fd::Dir::open_path(anchor, below, create)
    }

    /// Write `name` whole into the lane's directory `dir`: a fresh file renamed
    /// over it, never through a link (KT-2131).
    pub fn write_in_write_root(&self, dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            self.open_in_write_root(dir, false)?
                .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?
                .write_file(name, bytes)
        }
        #[cfg(not(unix))]
        {
            std::fs::write(dir.join(name), bytes)
        }
    }

    /// Create `dir` of a write root, its missing parents too, never through a link.
    pub fn create_in_write_root(&self, dir: &Path) -> std::io::Result<()> {
        #[cfg(unix)]
        {
            self.open_in_write_root(dir, true).map(|_| ())
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(dir)
        }
    }

    /// The lane's own scratch directory (KT-1255): inside the Cargo target, so
    /// inside a write root, and the `TMPDIR` of a sandboxed lane build, which
    /// is thereby granted no global `/tmp`.
    pub fn tmp_dir(&self) -> PathBuf {
        self.cargo_target_dir.join(".kronn-tmp")
    }

    /// Directories the worker reads but never writes: the host's dependency
    /// caches and the main checkout's installed frontend dependencies.
    pub fn read_roots(&self, caches: &SharedCaches) -> Vec<PathBuf> {
        let mut roots = Vec::new();
        roots.extend(caches.cargo_registry());
        roots.extend(caches.cargo_git());
        roots.extend(caches.pnpm_stores.iter().cloned());
        if let Some(source) = self.frontend_deps_source().filter(|path| path.is_dir()) {
            roots.push(source);
        }
        for (path, _) in self.layered_dependency_dirs().0 {
            if let Some(source) = self
                .main_checkout
                .as_ref()
                .map(|root| root.join(&path))
                .filter(|source| source.is_dir() && !roots.contains(source))
            {
                roots.push(source);
            }
        }
        roots
    }

    /// KT-1747 — the dependency directories this lane layers besides the
    /// frontend's own (which keeps its dedicated link, see
    /// [`WorkerLane::link_frontend_deps`]): the ones detected from the
    /// worktree's manifests at any depth, or exactly the project's own list
    /// ([`crate::core::task_worker_lane_settings`]). Each is paired with its
    /// path relative to the repository; the second list holds the entries of
    /// the project's list that name no directory inside the repository.
    fn layered_dependency_dirs(&self) -> (Vec<(String, PathBuf)>, Vec<String>) {
        let settings = crate::core::task_worker_lane_settings::effective_for(
            &self.worktree,
            self.main_checkout.as_deref(),
        );
        let profile = crate::core::project_toolchains::detect_toolchains(&self.worktree);
        let (dirs, rejected) = crate::core::project_toolchains::dependency_dirs(
            &profile,
            settings.dependency_dirs.as_deref(),
        );
        let frontend = format!("{FRONTEND_DIR}/{NODE_MODULES}");
        let dirs = dirs
            .into_iter()
            .filter(|dir| *dir != frontend)
            .map(|dir| {
                let destination = self.worktree.join(&dir);
                (dir, destination)
            })
            .collect();
        (dirs, rejected)
    }

    /// KT-1751 review — every dependency directory this lane takes from the
    /// main checkout (relative to the repository, `/` separated): the layered
    /// ones and the frontend's own link.
    pub fn dependency_paths(&self) -> Vec<String> {
        let (layered, _) = self.layered_dependency_dirs();
        std::iter::once(format!("{FRONTEND_DIR}/{NODE_MODULES}"))
            .chain(layered.into_iter().map(|(path, _)| path))
            .collect()
    }

    /// Environment a task worker gets so no env-prefixed command is needed.
    /// `CARGO_HOME` is set only when its registry link is in place; otherwise
    /// Cargo keeps the host's default and the smoke check reports what happens.
    pub fn env(&self, provisioned: &Provisioned) -> Vec<(&'static str, OsString)> {
        let mut env = vec![
            (KRONN_DATA_DIR_ENV, self.data_dir.clone().into_os_string()),
            (
                CARGO_TARGET_DIR_ENV,
                self.cargo_target_dir.clone().into_os_string(),
            ),
            (CARGO_NET_OFFLINE_ENV, OsString::from("true")),
        ];
        env.extend(host_build_budget_env());
        let (backend, vite) = self.ports();
        env.push((KRONN_PORT_ENV, OsString::from(backend.to_string())));
        env.push((
            VITE_BACKEND_URL_ENV,
            OsString::from(format!("http://127.0.0.1:{backend}")),
        ));
        env.push((VITE_DEV_PORT_ENV, OsString::from(vite.to_string())));
        env.push((
            VITE_CACHE_DIR_ENV,
            self.data_dir.join("vite-cache").into_os_string(),
        ));
        env.push((E2E_CHROMIUM_SINGLE_PROCESS_ENV, OsString::from("1")));
        env.extend(self.compiler_temp_env());
        env.extend(self.package_manager_cache_env());
        if let Some(home) = self.effective_cargo_home(provisioned) {
            env.push((CARGO_HOME_ENV, home.into_os_string()));
        }
        env
    }

    /// KT-2024 — [`Self::env`] without what exists only because the sandbox refuses
    /// something (the network, the home's caches, Chromium's rendezvous).
    pub fn unconfined_env(&self, provisioned: &Provisioned) -> Vec<(&'static str, OsString)> {
        let caches: Vec<&str> = self
            .package_manager_cache_env()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        self.env(provisioned)
            .into_iter()
            .filter(|(name, _)| {
                ![CARGO_NET_OFFLINE_ENV, E2E_CHROMIUM_SINGLE_PROCESS_ENV].contains(name)
                    && !caches.contains(name)
            })
            .collect()
    }

    /// KT-1751 — the download cache of each package manager the project uses
    /// (npm, yarn, composer, found from the manifests at any depth), moved to
    /// `<data dir>/cache/<name>`: inside the lane, so inside a write root, instead
    /// of the user's home, which a lane may not write. Nothing is added for a
    /// project that uses none of them (Kronn's own lanes are unchanged).
    fn package_manager_cache_env(&self) -> Vec<(&'static str, OsString)> {
        let profile = crate::core::project_toolchains::detect_toolchains(&self.worktree);
        crate::core::project_toolchains::cache_env(&profile)
            .into_iter()
            .map(|(variable, folder)| {
                (
                    variable,
                    self.data_dir.join("cache").join(folder).into_os_string(),
                )
            })
            .collect()
    }

    /// The C compiler's environment of this lane (KT-1736, KT-1742): what keeps
    /// its temporary files inside the lane on macOS ([`CLANG_KEEP_TEMPS_IN_OBJ_DIR`],
    /// Apple clang's driver ignores `TMPDIR` for a `.S` source and the lane's
    /// sandbox refuses the directory it picks instead), for a project that builds
    /// C through `cc`; nothing elsewhere, so no cached build script is
    /// invalidated for nothing. The owner can set or clear it globally and per
    /// project (`LaneWarmConfig::compiler_env`); see
    /// [`crate::core::task_worker_lane_settings`].
    fn compiler_temp_env(&self) -> Vec<(&'static str, OsString)> {
        crate::core::task_worker_lane_settings::compiler_env_for(
            &self.worktree,
            self.main_checkout.as_deref(),
        )
    }

    /// The `CARGO_HOME` this lane's Cargo runs with, when one is set at all: the
    /// host's own (same absolute registry paths as the main checkout's builds,
    /// so a warm target is reusable) unless the private home was asked for.
    pub fn effective_cargo_home(&self, provisioned: &Provisioned) -> Option<PathBuf> {
        if !provisioned.cargo_home_ready {
            return None;
        }
        Some(
            provisioned
                .shared_cargo_home
                .clone()
                .unwrap_or_else(|| self.cargo_home.clone()),
        )
    }

    /// The lane's own backend and Vite ports, stable for its name, so whatever
    /// the worker serves never takes the host Kronn's port.
    pub fn ports(&self) -> (u16, u16) {
        // FNV-1a: stable across processes, unlike the std hasher.
        let hash = self
            .name
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            });
        let slot = (hash % u64::from(LANE_PORT_SLOTS)) as u16;
        let backend = LANE_PORT_BASE + 2 * slot;
        (backend, backend + 1)
    }

    fn frontend_dir(&self) -> PathBuf {
        self.worktree.join(FRONTEND_DIR)
    }

    fn frontend_deps_source(&self) -> Option<PathBuf> {
        self.main_checkout
            .as_ref()
            .map(|root| root.join(FRONTEND_DIR).join(NODE_MODULES))
    }

    /// Create the lane's directories and link the read-only dependency caches.
    /// Idempotent and best effort: what could not be prepared is reported in the
    /// result (and ends up in the capability record), never raised, so a missing
    /// cache degrades to "cannot run those tests" instead of "cannot start".
    pub fn provision(&self, caches: &SharedCaches) -> Provisioned {
        self.provision_with(caches, private_cargo_home_requested())
    }

    /// [`WorkerLane::provision`] with the `CARGO_HOME` choice made explicit:
    /// `private_cargo_home` keeps KT-1246's lane-private home.
    pub fn provision_with(&self, caches: &SharedCaches, private_cargo_home: bool) -> Provisioned {
        let mut warnings = Vec::new();
        // A lane target beside the repo must never make the main checkout look
        // dirty: the integration preflight refuses a dirty target. A project
        // that already ignores `/target/` writes nothing.
        if let Some(root) = self.main_checkout.as_ref() {
            // KT-1595: provisioning runs on every worker launch, correction
            // rounds included, so after an agent: the rule goes to the exclude
            // of the git directory resolved from the REGISTERED checkout (a
            // linked worktree or a project below the repo top included),
            // never from the lane's pointer.
            if let Err(error) = crate::core::worktree::ensure_local_git_exclude_pinned_for(
                root,
                root,
                LANE_TARGET_EXCLUDE,
            ) {
                warnings.push(format!(
                    "cannot ignore the lane target directories: {error}"
                ));
            }
        }
        for dir in [&self.cargo_target_dir, &self.data_dir] {
            if let Err(error) = self.create_in_write_root(dir) {
                warnings.push(format!("cannot create {}: {error}", dir.display()));
            }
        }
        let cargo_home_ready = self.link_cargo_home(caches, &mut warnings);
        let shared_cargo_home = caches
            .cargo_home
            .clone()
            .filter(|_| cargo_home_ready && !private_cargo_home);
        let frontend_deps = self.link_frontend_deps();
        // A `node_modules/` rule matches directories only, so the link would
        // show as an untracked file and the delivery would find the worktree
        // dirty. Judged from inside the worktree, where the link exists.
        if matches!(frontend_deps, FrontendDeps::Linked(_)) && self.worktree.join(".git").exists() {
            // KT-1595: judged from the lane, written to the registered
            // checkout's exclude (the one a linked worktree shares). Without a
            // registered checkout (an unmanaged layout) nothing is written:
            // the lane's `.git` pointer is not trusted after an agent ran.
            let written = match self.main_checkout.as_deref() {
                Some(root) => crate::core::worktree::ensure_local_git_exclude_pinned_for(
                    &self.worktree,
                    root,
                    FRONTEND_DEPS_EXCLUDE,
                ),
                None => Err("the lane has no registered checkout".to_string()),
            };
            if let Err(error) = written {
                warnings.push(format!("cannot ignore the node_modules link: {error}"));
            }
        }
        let (layered, rejected) = self.layered_dependency_dirs();
        warnings.extend(rejected.into_iter().map(|entry| {
            format!(
                "dependency_dirs entry `{entry}` is not a directory inside the repository: \
                 ignored"
            )
        }));
        let mut dependency_layers = Vec::new();
        for (path, destination) in layered {
            let source = self
                .main_checkout
                .as_ref()
                .map(|root| root.join(&path))
                .filter(|source| source.is_dir());
            let state = self.link_deps_at(&destination, source);
            if matches!(state, FrontendDeps::Linked(_)) && self.worktree.join(".git").exists() {
                // KT-1595, as for the frontend link above: judged from the
                // lane, written to the REGISTERED checkout's exclude, never to
                // wherever the lane's (agent-writable) `.git` pointer says.
                let written = match self.main_checkout.as_deref() {
                    Some(root) => crate::core::worktree::ensure_local_git_exclude_pinned_for(
                        &self.worktree,
                        root,
                        &format!("/{path}"),
                    ),
                    None => Err("the lane has no registered checkout".to_string()),
                };
                if let Err(error) = written {
                    warnings.push(format!("cannot ignore the {path} layer: {error}"));
                }
            }
            dependency_layers.push(DependencyLayer { path, state });
        }
        // KT-1747: a dependency directory the main checkout has not installed
        // is a launch warning, not a silent gap: it names the command.
        let missing: Vec<String> =
            std::iter::once((format!("{FRONTEND_DIR}/{NODE_MODULES}"), &frontend_deps))
                .chain(
                    dependency_layers
                        .iter()
                        .map(|layer| (layer.path.clone(), &layer.state)),
                )
                .filter(|(_, state)| **state == FrontendDeps::SourceMissing)
                .map(|(path, _)| path)
                .collect();
        if !missing.is_empty() {
            let profile = crate::core::project_toolchains::detect_toolchains(&self.worktree);
            // A package of a Node workspace has no install of its own (its
            // dependencies are hoisted to the workspace root, whose own layer
            // carries the warning when it is missing).
            let workspace_package = |path: &str| {
                profile.iter().any(|root| {
                    root.workspace.is_some() && root.dependency_path().as_deref() == Some(path)
                })
            };
            warnings.extend(
                missing
                    .iter()
                    .filter(|path| !workspace_package(path))
                    .map(|path| {
                        crate::core::project_toolchains::missing_dependency_notice(&profile, path)
                    }),
            );
        }
        Provisioned {
            frontend_deps,
            dependency_layers,
            cargo_home_ready,
            shared_cargo_home,
            warnings,
        }
    }

    fn link_cargo_home(&self, caches: &SharedCaches, warnings: &mut Vec<String>) -> bool {
        let Some(registry) = caches.cargo_registry() else {
            return false;
        };
        // The links below are made by path: in a directory just checked (or
        // made) without a link on the way.
        if let Err(error) = self.create_in_write_root(&self.cargo_home) {
            warnings.push(format!(
                "cannot create {}: {error}",
                self.cargo_home.display()
            ));
            return false;
        }
        let mut links = vec![("registry", Some(registry))];
        links.push(("git", caches.cargo_git()));
        // Source replacement (a mirror, vendored crates) lives in the user's
        // config; credentials are deliberately not linked.
        links.push(("config.toml", caches.cargo_config()));
        let mut registry_ready = false;
        for (name, source) in links {
            let Some(source) = source else { continue };
            match ensure_symlink(&source, &self.cargo_home.join(name)) {
                Ok(_) => registry_ready |= name == "registry",
                Err(error) => warnings.push(error),
            }
        }
        registry_ready
    }

    fn link_frontend_deps(&self) -> FrontendDeps {
        let frontend = self.frontend_dir();
        if !frontend.join("package.json").is_file() {
            return FrontendDeps::NotApplicable;
        }
        let destination = frontend.join(NODE_MODULES);
        let source = self.frontend_deps_source().filter(|path| path.is_dir());
        self.link_deps_at(&destination, source)
    }

    /// Make `destination` (a dependency directory of the worktree) available
    /// from `source` (the main checkout's): layered entry by entry, never
    /// replacing a directory the project has of its own.
    fn link_deps_at(&self, destination: &Path, source: Option<PathBuf>) -> FrontendDeps {
        let destination = destination.to_path_buf();
        // KT-2131 — a link on the way would lead the layer (and its marker) out.
        if let Some(parent) = destination.parent() {
            if let Err(error) = self.create_in_write_root(parent) {
                return FrontendDeps::Failed(format!(
                    "{} cannot be reached without a link: {error}",
                    parent.display()
                ));
            }
        }
        match std::fs::symlink_metadata(&destination) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                // KT-1246 linked the whole directory, so Vite's config loader
                // (`node_modules/.vite-temp`) could not write (KT-1266). A link
                // to the main checkout's directory is replaced by the layer
                // below; any other link that resolves is the worker's own.
                let ours = source.as_ref().is_some_and(|source| {
                    std::fs::read_link(&destination).is_ok_and(|target| &target == source)
                });
                if destination.is_dir() && !ours {
                    return FrontendDeps::AlreadyPresent;
                }
                self.layer_frontend_deps(&destination, source, true)
            }
            // A real directory is left alone; a layer of ours is kept in step
            // with the main checkout's (a package installed since).
            Ok(_) if destination.is_dir() => {
                if let Some(source) = source.filter(|_| destination.join(LAYER_MARKER).is_file()) {
                    let _ = link_entries(&source, &destination);
                }
                FrontendDeps::AlreadyPresent
            }
            Ok(_) => FrontendDeps::Failed(format!(
                "{} exists and is not a directory",
                destination.display()
            )),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.layer_frontend_deps(&destination, source, false)
            }
            Err(error) => FrontendDeps::Failed(error.to_string()),
        }
    }

    /// `frontend/node_modules` as a real, writable directory whose entries link
    /// to the main checkout's: Vite bundles its config under
    /// `node_modules/.vite-temp` and fails with EPERM when that is a read-only
    /// link, whatever flag the worker passes or forgets (KT-1266). What the
    /// entries resolve to is still outside every write root.
    fn layer_frontend_deps(
        &self,
        destination: &Path,
        source: Option<PathBuf>,
        replace_link: bool,
    ) -> FrontendDeps {
        let Some(source) = source else {
            return FrontendDeps::SourceMissing;
        };
        if replace_link {
            if let Err(error) = std::fs::remove_file(destination) {
                return FrontendDeps::Failed(format!(
                    "cannot replace the link {}: {error}",
                    destination.display()
                ));
            }
        }
        if let Err(error) = self.create_in_write_root(destination) {
            return FrontendDeps::Failed(format!(
                "cannot create {}: {error}",
                destination.display()
            ));
        }
        if let Err(error) = link_entries(&source, destination) {
            return FrontendDeps::Failed(error);
        }
        if let Err(error) = self.write_in_write_root(destination, LAYER_MARKER, b"") {
            return FrontendDeps::Failed(format!("cannot mark {}: {error}", destination.display()));
        }
        FrontendDeps::Linked(source)
    }
}

#[path = "task_worker_env_layers.rs"]
mod layers;
use layers::link_entries;
#[path = "task_worker_env_probes.rs"]
mod probes;
pub use probes::check_frontend;
use probes::check_rust;

/// How the worktree's frontend dependencies were made available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FrontendDeps {
    /// The worktree has no `frontend/package.json`.
    NotApplicable,
    /// `frontend/node_modules` is a read-only link to the main checkout's.
    Linked(PathBuf),
    /// `frontend/node_modules` already existed; left untouched.
    AlreadyPresent,
    /// The main checkout has nothing to reuse (and no network install exists).
    SourceMissing,
    Failed(String),
}

fn private_cargo_home_requested() -> bool {
    crate::core::child_env::var_os(PRIVATE_CARGO_HOME_ENV)
        .and_then(|value| value.into_string().ok())
        .is_some_and(|value| matches!(value.trim(), "1" | "true" | "TRUE" | "yes"))
}

/// KT-1747 — how one dependency directory of the project (any toolchain, any
/// depth) was made available to the lane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyLayer {
    /// The directory, relative to the repository, `/` separated.
    pub path: String,
    pub state: FrontendDeps,
}

/// What [`WorkerLane::provision`] managed to prepare.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provisioned {
    pub frontend_deps: FrontendDeps,
    /// Every other dependency directory the lane layers (KT-1747): `vendor/`,
    /// `Pods/`, a nested package's `node_modules/`.
    pub dependency_layers: Vec<DependencyLayer>,
    pub cargo_home_ready: bool,
    /// The host's own `CARGO_HOME`, when the lane runs with it rather than with
    /// its private one (see [`CARGO_HOME_ENV`]).
    pub shared_cargo_home: Option<PathBuf>,
    pub warnings: Vec<String>,
}

/// The host's reusable dependency caches, read-only for a worker.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SharedCaches {
    /// The operator's real `CARGO_HOME`, when it exists.
    pub cargo_home: Option<PathBuf>,
    /// pnpm content stores that exist on this host.
    pub pnpm_stores: Vec<PathBuf>,
}

impl SharedCaches {
    /// Resolve the caches from the backend's own environment.
    pub fn discover(main_checkout: Option<&Path>) -> Self {
        let var = |name: &str| crate::core::child_env::var_os(name).map(PathBuf::from);
        let home = var("HOME").or_else(|| var("USERPROFILE"));
        Self::from_roots(
            home.as_deref(),
            var("CARGO_HOME").as_deref(),
            var("PNPM_HOME").as_deref(),
            var("XDG_DATA_HOME").as_deref(),
            main_checkout,
        )
    }

    /// Pure resolution: only directories that exist are kept.
    pub fn from_roots(
        home: Option<&Path>,
        cargo_home: Option<&Path>,
        pnpm_home: Option<&Path>,
        xdg_data_home: Option<&Path>,
        main_checkout: Option<&Path>,
    ) -> Self {
        let cargo_home = cargo_home
            .map(Path::to_path_buf)
            .or_else(|| home.map(|home| home.join(".cargo")))
            .filter(|path| path.is_dir())
            .and_then(|path| path.canonicalize().ok());
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(pnpm_home) = pnpm_home {
            candidates.push(pnpm_home.join("store"));
        }
        if let Some(data) = xdg_data_home {
            candidates.push(data.join("pnpm").join("store"));
        }
        if let Some(home) = home {
            candidates.push(home.join("Library").join("pnpm").join("store"));
            candidates.push(home.join(".local").join("share").join("pnpm").join("store"));
        }
        if let Some(root) = main_checkout {
            candidates.push(root.join(".pnpm-store"));
        }
        let mut pnpm_stores: Vec<PathBuf> = Vec::new();
        for candidate in candidates {
            if let Ok(canonical) = candidate.canonicalize() {
                if canonical.is_dir() && !pnpm_stores.contains(&canonical) {
                    pnpm_stores.push(canonical);
                }
            }
        }
        Self {
            cargo_home,
            pnpm_stores,
        }
    }

    pub fn cargo_registry(&self) -> Option<PathBuf> {
        self.cargo_home
            .as_ref()
            .map(|home| home.join("registry"))
            .filter(|path| path.is_dir())
    }

    pub fn cargo_git(&self) -> Option<PathBuf> {
        self.cargo_home
            .as_ref()
            .map(|home| home.join("git"))
            .filter(|path| path.is_dir())
    }

    fn cargo_config(&self) -> Option<PathBuf> {
        self.cargo_home
            .as_ref()
            .map(|home| home.join("config.toml"))
            .filter(|path| path.is_file())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum LinkState {
    Created,
    AlreadyLinked,
}

/// Link `destination` to `source`, replacing a link that points elsewhere. A
/// real file or directory at `destination` is never touched: it is the
/// operator's (or the worker's) own and is reported as an error.
pub fn ensure_symlink(source: &Path, destination: &Path) -> Result<LinkState, String> {
    match std::fs::symlink_metadata(destination) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            if std::fs::read_link(destination).is_ok_and(|current| current == source) {
                return Ok(LinkState::AlreadyLinked);
            }
            std::fs::remove_file(destination).map_err(|error| {
                format!("cannot replace the link {}: {error}", destination.display())
            })?;
        }
        Ok(_) => {
            return Err(format!(
                "{} already exists and is not a link; left untouched",
                destination.display()
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!("cannot inspect {}: {error}", destination.display()));
        }
    }
    symlink(source, destination).map_err(|error| {
        format!(
            "cannot link {} to {}: {error}",
            destination.display(),
            source.display()
        )
    })?;
    Ok(LinkState::Created)
}

#[cfg(unix)]
fn symlink(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(source, destination)
}

#[cfg(windows)]
fn symlink(source: &Path, destination: &Path) -> std::io::Result<()> {
    if source.is_dir() {
        std::os::windows::fs::symlink_dir(source, destination)
    } else {
        std::os::windows::fs::symlink_file(source, destination)
    }
}

/// Prepare the lane of the worktree a task worker is about to start in.
pub fn prepare_launch(work_dir: &Path) -> Result<(WorkerLane, Provisioned), String> {
    let worktree = work_dir.canonicalize().map_err(|error| {
        format!(
            "cannot canonicalize task worktree {}: {error}",
            work_dir.display()
        )
    })?;
    let lane = WorkerLane::for_worktree(&worktree)?;
    let caches = SharedCaches::discover(lane.main_checkout.as_deref());
    let provisioned = lane.provision(&caches);
    Ok((lane, provisioned))
}

/// Give a task-worker process its lane environment. Provisioning failures are
/// logged and never refuse the launch: the capability record says what works.
pub fn apply_launch_env(command: &mut std::process::Command, work_dir: &Path) {
    match prepare_launch(work_dir) {
        Ok((lane, provisioned)) => {
            for warning in &provisioned.warnings {
                tracing::warn!(lane = %lane.name, "task worker lane: {warning}");
            }
            let budget_names: Vec<&str> = host_build_budget_env()
                .into_iter()
                .map(|(name, _)| name)
                .collect();
            for (name, value) in lane.env(&provisioned) {
                // The lane's budget yields to what the launch already carries
                // and to the operator's own values.
                let value = if budget_names.contains(&name) {
                    match budget_value(command, name, value, &crate::core::child_env::parent_var) {
                        Some(value) => value,
                        None => continue,
                    }
                } else {
                    value
                };
                command.env(name, value);
            }
        }
        Err(error) => tracing::warn!("task worker lane not applied: {error}"),
    }
}

// ─── Shell command time limits (KT-1718) ──────────────────────────────────

/// Claude Code's own variable for the time a shell command gets when it names
/// no limit.
pub const BASH_DEFAULT_TIMEOUT_ENV: &str = "BASH_DEFAULT_TIMEOUT_MS";
/// Claude Code's own variable for the longest a shell command may run, whatever
/// it asks for. Unset, the cap is 10 minutes: a cold test-profile build outlasts
/// it, each timeout kills the compiler, and the worker loses the turn.
pub const BASH_MAX_TIMEOUT_ENV: &str = "BASH_MAX_TIMEOUT_MS";

/// Settings > Workers, published by `config::save` and at boot. The defaults
/// are the model's, so a launch before the first publication matches a fresh
/// config.
static BASH_DEFAULT_TIMEOUT_MS: AtomicU64 =
    AtomicU64::new(crate::models::DEFAULT_BASH_DEFAULT_TIMEOUT_MIN as u64 * 60_000);
static BASH_MAX_TIMEOUT_MS: AtomicU64 =
    AtomicU64::new(crate::models::DEFAULT_BASH_MAX_TIMEOUT_MIN as u64 * 60_000);

/// Publish the owner's Settings > Workers shell limits to this process.
pub fn set_bash_timeouts(workers: &crate::models::WorkersConfig) {
    let (default_ms, max_ms) = workers.effective_bash_timeouts_ms();
    BASH_DEFAULT_TIMEOUT_MS.store(default_ms, Ordering::Relaxed);
    BASH_MAX_TIMEOUT_MS.store(max_ms, Ordering::Relaxed);
}

/// The two variables Kronn sets on a Claude task worker, as `(name, value)`.
pub fn bash_timeout_env(default_ms: u64, max_ms: u64) -> [(&'static str, String); 2] {
    [
        (BASH_DEFAULT_TIMEOUT_ENV, default_ms.min(max_ms).to_string()),
        (BASH_MAX_TIMEOUT_ENV, max_ms.to_string()),
    ]
}

/// Give a Claude task worker the shell limits of Settings > Workers. They win
/// over the backend's own environment: the worker's limit is a Kronn setting,
/// not whatever shell the owner started Kronn from.
pub fn apply_bash_timeouts(command: &mut std::process::Command) {
    for (name, value) in bash_timeout_env(
        BASH_DEFAULT_TIMEOUT_MS.load(Ordering::Relaxed),
        BASH_MAX_TIMEOUT_MS.load(Ordering::Relaxed),
    ) {
        command.env(name, value);
    }
}

// ─── Toolchain smoke check ────────────────────────────────────────────────

/// One capability a worker can rely on, with the reason it can or cannot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capability {
    pub available: bool,
    pub reason: String,
}

impl Capability {
    fn yes(reason: impl Into<String>) -> Self {
        Self {
            available: true,
            reason: reason.into(),
        }
    }

    fn no(reason: impl Into<String>) -> Self {
        Self {
            available: false,
            reason: reason.into(),
        }
    }

    /// The project has no such toolchain, or does not test with this tool: the
    /// brief says nothing about it instead of calling it unavailable.
    pub fn is_not_applicable(&self) -> bool {
        !self.available && self.reason.starts_with("not applicable")
    }
}

/// What a worker can run in its lane, recorded on the execution at launch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolchainCapabilities {
    pub rust_tests: Capability,
    pub frontend_tests: Capability,
    pub port_binding: Capability,
}

impl ToolchainCapabilities {
    /// A capability set for a launch whose check could not run at all.
    pub fn unverified(reason: &str) -> Self {
        Self {
            rust_tests: Capability::no(reason),
            frontend_tests: Capability::no(reason),
            port_binding: Capability::no(reason),
        }
    }

    pub fn any_available(&self) -> bool {
        self.rust_tests.available || self.frontend_tests.available || self.port_binding.available
    }
}

/// A bounded command of the smoke check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeCommand {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, OsString)>,
    pub timeout: Duration,
    /// KT-1633: how urgently the command wants the CPU. Every runner applies it
    /// (the plain one and, beneath the OS sandbox, the confined one), so a
    /// worker's build yields to the owner's applications whichever way it runs.
    pub priority: Priority,
    /// KT-1649: start from an empty environment and give the command only
    /// `env`, instead of the sealed environment its route inherits. For a
    /// command that must not see the host's registry settings or tokens
    /// (`NPM_CONFIG_*`, a user-level credential variable).
    pub clean_env: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeOutcome {
    pub success: bool,
    /// Trailing output (success) or the failure's diagnostic.
    pub detail: String,
}

/// How the smoke check runs a command; injectable so both outcomes are testable.
pub trait ProbeRunner: Send + Sync {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome;

    /// [`ProbeRunner::run`] that stops the command when `cancel` fires,
    /// reporting a failure. A runner that cannot interrupt a probe keeps this
    /// default and simply runs it to its end.
    fn run_cancellable(&self, probe: &ProbeCommand, cancel: &CancellationToken) -> ProbeOutcome {
        let _ = cancel;
        self.run(probe)
    }

    /// Whether every command this runner starts runs under the worker's sandbox
    /// profile (KT-1255, `core::task_worker_sandbox`). The plain process runner
    /// does not: it is for Kronn's own commands, never for a lane's build.
    fn confined(&self) -> bool {
        false
    }
}

/// Runs probes as real child processes with the sealed Kronn environment plus
/// the lane's own variables.
pub struct ProcessProbeRunner;

impl ProbeRunner for ProcessProbeRunner {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        self.run_cancellable(probe, &CancellationToken::new())
    }

    fn run_cancellable(&self, probe: &ProbeCommand, cancel: &CancellationToken) -> ProbeOutcome {
        run_process(probe, cancel, false)
    }
}

/// [`ProcessProbeRunner`] that also ends the command's session when it exits: its
/// process group and, on macOS and Linux, every other member of its session (a
/// child that moved to a group of its own) are killed before it is reaped
/// (KT-1727, the integration seed's builds). A child that made a session of its
/// own (`setsid`) escapes.
pub struct SessionEndingProbeRunner;

impl ProbeRunner for SessionEndingProbeRunner {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        self.run_cancellable(probe, &CancellationToken::new())
    }

    fn run_cancellable(&self, probe: &ProbeCommand, cancel: &CancellationToken) -> ProbeOutcome {
        run_process(probe, cancel, true)
    }
}

fn run_process(
    probe: &ProbeCommand,
    cancel: &CancellationToken,
    end_session: bool,
) -> ProbeOutcome {
    #[cfg(not(unix))]
    let _ = end_session;
    let failure = |detail: String| ProbeOutcome {
        success: false,
        detail,
    };
    let mut command = crate::core::cmd::sync_cmd_with(
        &probe.program,
        crate::core::child_env::ChildRoute::Tool,
        probe.priority,
    );
    command.args(&probe.args).current_dir(&probe.cwd);
    if probe.clean_env {
        command.env_clear();
    }
    for (name, value) in &probe.env {
        command.env(name, value);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    detach_from_terminal(&mut command);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => return failure(format!("cannot start `{}`: {error}", probe.program)),
    };
    let stdout = child.stdout.take().map(|pipe| drain_output(pipe, false));
    let stderr = child.stderr.take().map(|pipe| drain_output(pipe, true));
    let deadline = Instant::now() + probe.timeout;
    let mut cancelled = false;
    let status = loop {
        // Reaped only once its session is ended: the unreaped leader keeps the ids.
        #[cfg(unix)]
        let exited = !end_session || exited_unreaped(&child);
        #[cfg(not(unix))]
        let exited = true;
        if exited {
            #[cfg(unix)]
            if end_session {
                end_session_of(&child);
            }
            match child.try_wait() {
                Ok(Some(status)) => break Some(status),
                Ok(None) => {}
                Err(error) => return failure(format!("cannot wait for the probe: {error}")),
            }
        }
        let stop = cancel.is_cancelled() || Instant::now() >= deadline;
        if stop {
            #[cfg(unix)]
            if end_session {
                end_session_of(&child);
            }
            kill_process_tree(&mut child);
            cancelled = cancel.is_cancelled();
            break None;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    // KT-2226 — the pipes close when the last process holding them exits, and
    // one the probe started in a session of its own outlives it: waiting for
    // that end would hold the caller (a lane warm-up) with no process of its
    // own left. The output is waited for a short while after the probe ended;
    // past that the reader is left behind and the probe reports what it read
    // until then (its exit status still decides the outcome).
    let drained_by = Instant::now() + PROBE_DRAIN_GRACE;
    let collect = |drain: Option<Drain>| {
        drain
            .map(|drain| drain.collect(drained_by))
            .unwrap_or_default()
    };
    let (stdout, stderr) = (collect(stdout), collect(stderr));
    let first_errors = stderr.first_errors;
    let text = |bytes: Vec<u8>| String::from_utf8_lossy(&bytes).trim().to_string();
    let (stdout, stderr) = (text(stdout.tail), text(stderr.tail));
    let detail = if stderr.is_empty() { stdout } else { stderr };
    let detail = detail.split_whitespace().collect::<Vec<_>>().join(" ");
    match status {
        Some(status) if status.success() => ProbeOutcome {
            success: true,
            detail,
        },
        Some(status) => failure(format!(
            "exited with {status}: {}",
            failure_detail(&first_errors, &detail)
        )),
        None if cancelled => failure("cancelled".to_string()),
        None => failure(format!("timed out after {}s", probe.timeout.as_secs())),
    }
}

/// Start `command` in a session of its own (KT-1255).
///
/// The session leader is also the leader of a fresh process group, so a
/// timeout or a cancel takes `cargo`'s `rustc` children with it instead of
/// leaving them compiling (`kill_process_tree`). And, unlike a bare
/// `process_group(0)` — which stays in the backend's session — the command has
/// no controlling terminal: a worker-written `build.rs` cannot open `/dev/tty`
/// and push keystrokes into the operator's shell (`TIOCSTI`) when the backend
/// runs in a terminal. `setsid` must not follow `setpgid` (a group leader
/// cannot create a session), so this replaces `process_group`, never adds to it.
#[cfg(unix)]
pub fn detach_from_terminal(command: &mut std::process::Command) {
    // SAFETY: the hook only calls `setsid`, which is async-signal-safe, and
    // touches no memory of the parent.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(command, || {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Kill the probe and everything it started (it leads its own session and
/// process group), then reap it.
fn kill_process_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    kill_process_group(child);
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(unix)]
fn kill_process_group(child: &std::process::Child) {
    // SAFETY: `killpg` takes a plain process-group id; the child is the
    // leader of the group it was spawned into.
    unsafe {
        libc::killpg(child.id() as libc::pid_t, libc::SIGKILL);
    }
}

/// Kill the child's process group, then every process left in its session.
#[cfg(unix)]
fn end_session_of(child: &std::process::Child) {
    let session = child.id() as libc::pid_t;
    kill_process_group(child);
    // A member may fork while it is killed: a few rounds, until none is left.
    for _ in 0..20 {
        let members: Vec<libc::pid_t> = session_members(session)
            .into_iter()
            .filter(|pid| *pid != session)
            .collect();
        if members.is_empty() {
            break;
        }
        for pid in members {
            // SAFETY: `getsid` reads, `kill` signals a plain pid; read again just
            // before the kill, so a pid reused since the listing is not hit.
            unsafe {
                if libc::getsid(pid) == session {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The live processes of session `session`.
#[cfg(target_os = "macos")]
fn session_members(session: libc::pid_t) -> Vec<libc::pid_t> {
    // SAFETY: a null buffer asks for the count; the second call fills the
    // buffer it is given, of the size it is told.
    let count = unsafe { libc::proc_listallpids(std::ptr::null_mut(), 0) };
    if count <= 0 {
        return Vec::new();
    }
    let mut pids: Vec<libc::pid_t> = vec![0; count as usize + 64];
    let bytes = (pids.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
    // SAFETY: as above.
    let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
    pids.truncate((filled.max(0) as usize).min(pids.len()));
    // SAFETY: `getsid` only reads the session of a pid.
    pids.retain(|pid| *pid > 0 && unsafe { libc::getsid(*pid) } == session);
    pids
}

#[cfg(target_os = "linux")]
fn session_members(session: libc::pid_t) -> Vec<libc::pid_t> {
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.parse::<libc::pid_t>().ok())
        // SAFETY: `getsid` only reads the session of a pid.
        .filter(|pid| unsafe { libc::getsid(*pid) } == session)
        .collect()
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
fn session_members(_session: libc::pid_t) -> Vec<libc::pid_t> {
    Vec::new()
}

/// Has the child exited, left unreaped (`WNOWAIT`)? A failed `waitid` (other
/// than an interrupted one, retried) says yes, so the wait that follows reports it.
#[cfg(unix)]
fn exited_unreaped(child: &std::process::Child) -> bool {
    loop {
        // SAFETY: `waitid` only writes the zeroed `siginfo_t` it is given.
        let (status, info) = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            let status = libc::waitid(
                libc::P_PID,
                child.id() as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            );
            (status, info)
        };
        if status == 0 {
            // SAFETY: `si_pid` reads the field `waitid` filled.
            return unsafe { info.si_pid() } != 0;
        }
        if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return true;
        }
    }
}

/// What a probe's pipe held: its last [`PROBE_DETAIL_BYTES`] and, when scanned,
/// the first error lines it printed (KT-1736).
#[derive(Default)]
struct Captured {
    tail: Vec<u8>,
    first_errors: Vec<String>,
}

/// Whether `line` reports an error: a compiler's (`clang: error:`, `error[E…]`,
/// `fatal error:`), cargo's (`error: failed to run custom build command`), a
/// build script's (`error occurred in cc-rs`) or a panic. A mere mention of the
/// word (`std::error::Error` in a warning) is not one.
fn is_error_line(line: &str) -> bool {
    let line = line.trim().to_ascii_lowercase();
    line.starts_with("error")
        || line.contains(": error")
        || line.contains("fatal error")
        || line.contains("error occurred")
        || line.contains("panicked at")
}

/// `line` on one line, clipped to [`PROBE_ERROR_LINE_CHARS`] around an ellipsis
/// that keeps both its start and its end.
fn clip_error_line(line: &str) -> String {
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = line.chars().collect();
    if chars.len() <= PROBE_ERROR_LINE_CHARS {
        return line;
    }
    let head = PROBE_ERROR_LINE_CHARS * 5 / 8;
    let end = PROBE_ERROR_LINE_CHARS - head;
    format!(
        "{} … {}",
        chars[..head].iter().collect::<String>(),
        chars[chars.len() - end..].iter().collect::<String>()
    )
}

/// The reason of a failed probe: its first error lines (those its last output
/// does not already show), then its last output.
fn failure_detail(first_errors: &[String], tail: &str) -> String {
    let missing: Vec<&str> = first_errors
        .iter()
        .map(String::as_str)
        .filter(|line| !tail.contains(line))
        .collect();
    if missing.is_empty() {
        return tail.to_string();
    }
    format!(
        "first errors: {} | last output: {tail}",
        missing.join(" | ")
    )
}

/// What a pipe's reader has kept so far: the [`Captured`] output, and the line
/// it is in the middle of (scanned for an error once it ends).
#[derive(Default)]
struct Draining {
    captured: Captured,
    pending: Vec<u8>,
}

impl Draining {
    /// The line under way ends: keep it when it reports an error.
    fn flush(&mut self) {
        if self.captured.first_errors.len() < PROBE_FIRST_ERROR_LINES {
            let text = String::from_utf8_lossy(&self.pending);
            if is_error_line(&text) {
                self.captured.first_errors.push(clip_error_line(&text));
            }
        }
        self.pending.clear();
    }
}

/// A pipe being read on a thread of its own. KT-2226 — the reader writes into a
/// buffer shared with the probe, so what it read is there even when the pipe
/// never ends (a process the probe left behind holds it open).
struct Drain {
    shared: std::sync::Arc<std::sync::Mutex<Draining>>,
    reader: std::thread::JoinHandle<()>,
    scan_errors: bool,
}

impl Drain {
    /// The output read by `by`: all of it when the pipe ended by then, what was
    /// read so far otherwise (the reader is left behind, its pipe still open).
    fn collect(self, by: Instant) -> Captured {
        while !self.reader.is_finished() && Instant::now() < by {
            std::thread::sleep(Duration::from_millis(10));
        }
        let ended = self.reader.is_finished();
        if ended {
            let _ = self.reader.join();
        }
        let mut draining = self
            .shared
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // A pipe still open may be mid-line: that line is as far as it got.
        if !ended && self.scan_errors && !draining.pending.is_empty() {
            draining.flush();
        }
        std::mem::take(&mut draining.captured)
    }
}

/// Read a pipe to its end, keeping the last [`PROBE_DETAIL_BYTES`] and, when
/// `scan_errors`, the first [`PROBE_FIRST_ERROR_LINES`] error lines.
fn drain_output<R: Read + Send + 'static>(mut pipe: R, scan_errors: bool) -> Drain {
    let shared = std::sync::Arc::new(std::sync::Mutex::new(Draining::default()));
    let reader = std::thread::spawn({
        let shared = shared.clone();
        move || {
            let mut chunk = [0u8; 4096];
            while let Ok(read) = pipe.read(&mut chunk) {
                if read == 0 {
                    break;
                }
                let mut draining = shared
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let tail = &mut draining.captured.tail;
                tail.extend_from_slice(&chunk[..read]);
                if tail.len() > PROBE_DETAIL_BYTES {
                    let excess = tail.len() - PROBE_DETAIL_BYTES;
                    tail.drain(..excess);
                }
                if !scan_errors {
                    continue;
                }
                for &byte in &chunk[..read] {
                    if byte == b'\n' {
                        draining.flush();
                    } else if draining.pending.len() < PROBE_SCANNED_LINE_BYTES {
                        draining.pending.push(byte);
                    }
                }
            }
            let mut draining = shared
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if scan_errors && !draining.pending.is_empty() {
                draining.flush();
            }
        }
    });
    Drain {
        shared,
        reader,
        scan_errors,
    }
}

/// Provision the lane of `work_dir` and smoke-check it. Never fails: a lane
/// that cannot even be prepared is reported as unverified, with the reason.
pub fn check_worktree(
    work_dir: &Path,
    loopback_binding_allowed: bool,
    runner: &dyn ProbeRunner,
) -> ToolchainCapabilities {
    match prepare_launch(work_dir) {
        Ok((lane, provisioned)) => {
            for warning in &provisioned.warnings {
                tracing::warn!(lane = %lane.name, "task worker lane: {warning}");
            }
            smoke_check(&lane, &provisioned, loopback_binding_allowed, runner)
        }
        Err(error) => ToolchainCapabilities::unverified(&format!(
            "the worker lane could not be prepared: {error}"
        )),
    }
}

/// Check, with the worker's own lane environment, that it can build and test.
///
/// `loopback_binding_allowed` is the sandbox policy's `allowLocalBinding`: the
/// port capability needs both the policy and a bind that really works.
pub fn smoke_check(
    lane: &WorkerLane,
    provisioned: &Provisioned,
    loopback_binding_allowed: bool,
    runner: &dyn ProbeRunner,
) -> ToolchainCapabilities {
    smoke_check_with(
        lane,
        provisioned,
        loopback_binding_allowed,
        runner,
        &bind_loopback_port,
    )
}

/// [`smoke_check`] with the loopback bind injected, so a test never depends on
/// the host letting it bind a port.
pub fn smoke_check_with(
    lane: &WorkerLane,
    provisioned: &Provisioned,
    loopback_binding_allowed: bool,
    runner: &dyn ProbeRunner,
    bind: &dyn Fn() -> std::io::Result<u16>,
) -> ToolchainCapabilities {
    let env: Vec<(String, OsString)> = lane
        .env(provisioned)
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    ToolchainCapabilities {
        rust_tests: check_rust(lane, &env, runner),
        frontend_tests: check_frontend(lane, provisioned, &env, runner),
        port_binding: check_port_binding(loopback_binding_allowed, bind),
    }
}

fn bind_loopback_port() -> std::io::Result<u16> {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    Ok(listener.local_addr()?.port())
}

fn check_port_binding(
    loopback_binding_allowed: bool,
    bind: &dyn Fn() -> std::io::Result<u16>,
) -> Capability {
    if !loopback_binding_allowed {
        return Capability::no("the sandbox policy does not allow loopback binding");
    }
    match bind() {
        Ok(port) => Capability::yes(format!(
            "loopback binding is allowed by the sandbox policy and works (probed 127.0.0.1:{port})"
        )),
        Err(error) => Capability::no(format!("binding 127.0.0.1 failed: {error}")),
    }
}

/// Prove the lane's directory `dir` can be created and written, then leave it as
/// it was: a fresh file, never one reached through a link (KT-2131).
fn probe_writable(lane: &WorkerLane, dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let dir = lane
            .open_in_write_root(dir, true)?
            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
        let (_, name) = dir.create_temp(0o600)?;
        dir.unlink_file(&name)
    }
    #[cfg(not(unix))]
    {
        let _ = lane;
        std::fs::create_dir_all(dir)?;
        let marker = dir.join(".kronn-write-probe");
        std::fs::write(&marker, b"")?;
        std::fs::remove_file(&marker)
    }
}

#[cfg(test)]
#[path = "task_worker_env_test.rs"]
mod task_worker_env_test;

#[cfg(test)]
#[path = "task_worker_env_deps_test.rs"]
mod task_worker_env_deps_test;
