use super::*;
use crate::core::project_toolchains::CargoMetadata;
use crate::core::task_worker_env::ProbeOutcome;
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

const LOCK_A: &str = "[[package]]\nname = \"a\"\nversion = \"1.0.0\"\n";
const LOCK_B: &str = "[[package]]\nname = \"b\"\nversion = \"2.0.0\"\n";
/// A lock that lists the `cc` crate: the project builds C from a build script.
const LOCK_CC: &str = "[[package]]\nname = \"cc\"\nversion = \"1.0.0\"\n";

fn hash_of(lock: &str) -> String {
    Sha256::digest(lock.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A repo layout in a temp dir with a managed worktree holding a Rust crate.
struct Fixture {
    _dir: tempfile::TempDir,
    repo: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap();
    Fixture { _dir: dir, repo }
}

impl Fixture {
    fn lane(&self, name: &str, lock: &str) -> WorkerLane {
        let worktree = self
            .repo
            .join(".kronn")
            .join("worktrees")
            .join(format!("task-{name}"));
        std::fs::create_dir_all(worktree.join("backend")).unwrap();
        std::fs::write(worktree.join("backend").join("Cargo.toml"), "").unwrap();
        std::fs::write(worktree.join("backend").join("Cargo.lock"), lock).unwrap();
        WorkerLane::for_worktree(&worktree).unwrap()
    }

    fn target_root(&self) -> PathBuf {
        self.repo.join("target")
    }

    /// A lane target that finished a first build for `lock`.
    fn warm_lane_target(&self, name: &str, lock: &str) -> PathBuf {
        let target = self.target_root().join(format!("wt-{name}"));
        self.write_build(&target, name);
        std::fs::write(
            target.join(WARM_MARKER),
            serde_json::to_vec(&WarmMarker {
                lock_hash: hash_of(lock),
                completed_unix: 1,
                cargo_home: None,
                roots: Vec::new(),
            })
            .unwrap(),
        )
        .unwrap();
        target
    }

    /// The main checkout's own `target/`, with a build in it.
    fn main_target(&self) -> PathBuf {
        let target = self.target_root();
        self.write_build(&target, "main");
        target
    }

    fn write_build(&self, target: &Path, content: &str) {
        let debug = target.join(DEBUG_DIR);
        std::fs::create_dir_all(debug.join("deps")).unwrap();
        std::fs::write(debug.join(CARGO_BUILD_LOCK), "").unwrap();
        std::fs::write(debug.join("deps").join("libdep.rlib"), content).unwrap();
    }
}

fn settings() -> WarmStartSettings {
    WarmStartSettings::resolve(Some("3"), Some("2"), Some("60"), 8)
}

/// Where a crate of the fixture builds in the main checkout: `<repo>/target`,
/// the default of a repository whose crate is in `backend/` and whose
/// `.cargo/config.toml` says `target-dir = "target"` (Cargo itself is not run).
fn fixture_metadata(manifest_dir: &Path) -> Result<CargoMetadata, String> {
    let repo = manifest_dir
        .parent()
        .ok_or_else(|| "no parent".to_string())?;
    Ok(CargoMetadata {
        target_directory: repo.join("target"),
        workspace_root: manifest_dir.to_path_buf(),
    })
}

/// A seed-build runner that must not be reached: the host of `host()` aligns
/// nothing.
struct NeverRuns;

impl ProbeRunner for NeverRuns {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        panic!("no seed build expected, got {probe:?}");
    }
}

/// The warm host of a fixture project: no seed alignment, no compiler
/// environment, no declared command, Cargo's answer stubbed.
fn host() -> WarmHost<'static> {
    WarmHost {
        seed_alignment: false,
        compiler_env: Vec::new(),
        first_build_command: None,
        rust_roots: None,
        metadata: &fixture_metadata,
        seed_runner: &NeverRuns,
        lock_wait: Duration::from_millis(50),
        plan: None,
        integration_seed: None,
    }
}

/// A clone that records its calls and copies (the test's stand-in for APFS).
struct RecordingClone {
    calls: Mutex<Vec<(PathBuf, PathBuf)>>,
}

impl RecordingClone {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
        }
    }

    fn call(&self, source: &Path, destination: &Path) -> io::Result<()> {
        self.calls
            .lock()
            .unwrap()
            .push((source.to_path_buf(), destination.to_path_buf()));
        copy_dir(source, destination)
    }

    fn calls(&self) -> Vec<(PathBuf, PathBuf)> {
        self.calls.lock().unwrap().clone()
    }
}

fn copy_dir(source: &Path, destination: &Path) -> io::Result<()> {
    if source.is_file() {
        return std::fs::copy(source, destination).map(|_| ());
    }
    std::fs::create_dir_all(destination)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let target = destination.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

struct ScriptedBuild {
    calls: Mutex<Vec<ProbeCommand>>,
    outcome: ProbeOutcome,
    /// Whether this stand-in claims to run its commands under the OS sandbox.
    sandboxed: bool,
    /// A build whose directory ends with this fails with `failure_detail`.
    fails_in: Option<(PathBuf, String)>,
}

impl ScriptedBuild {
    fn ok() -> Self {
        Self::with(true, "")
    }

    fn with(success: bool, detail: &str) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            outcome: ProbeOutcome {
                success,
                detail: detail.into(),
            },
            sandboxed: false,
            fails_in: None,
        }
    }

    /// The same runner, claiming the lane's OS sandbox (a declared command runs
    /// only under one).
    fn sandboxed(mut self) -> Self {
        self.sandboxed = true;
        self
    }

    /// A runner whose build in a directory ending with `dir` fails.
    fn failing_in(mut self, dir: &str, detail: &str) -> Self {
        self.fails_in = Some((PathBuf::from(dir), detail.to_string()));
        self
    }

    fn calls(&self) -> Vec<ProbeCommand> {
        self.calls.lock().unwrap().clone()
    }
}

impl ProbeRunner for ScriptedBuild {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        self.calls.lock().unwrap().push(probe.clone());
        if let Some((dir, detail)) = &self.fails_in {
            if probe.cwd.ends_with(dir) {
                return ProbeOutcome {
                    success: false,
                    detail: detail.clone(),
                };
            }
        }
        self.outcome.clone()
    }

    fn confined(&self) -> bool {
        self.sandboxed
    }
}

fn provisioned() -> Provisioned {
    Provisioned {
        frontend_deps: crate::core::task_worker_env::FrontendDeps::NotApplicable,
        dependency_layers: Vec::new(),
        cargo_home_ready: false,
        shared_cargo_home: None,
        warnings: Vec::new(),
    }
}

/// A lane whose Cargo home is ready: the host's own (`shared`) or its private one.
fn provisioned_with_home(shared: Option<&Path>) -> Provisioned {
    Provisioned {
        cargo_home_ready: true,
        shared_cargo_home: shared.map(Path::to_path_buf),
        ..provisioned()
    }
}

fn warm_under(
    lane: &WorkerLane,
    provisioned: &Provisioned,
    runner: &dyn ProbeRunner,
    clone: &RecordingClone,
) -> WarmStartRecord {
    warm_lane(
        lane,
        provisioned,
        &settings(),
        &host(),
        &BuildGate::new(),
        runner,
        &|source, destination| clone.call(source, destination),
        |_| {},
    )
}

fn warm(
    lane: &WorkerLane,
    runner: &dyn ProbeRunner,
    clone: &RecordingClone,
    gate: &BuildGate,
) -> WarmStartRecord {
    warm_lane(
        lane,
        &provisioned(),
        &settings(),
        &host(),
        gate,
        runner,
        &|source, destination| clone.call(source, destination),
        |_| {},
    )
}

// ── Settings ─────────────────────────────────────────────────────────────

#[test]
fn jobs_default_to_half_of_the_performance_cores_and_never_below_one() {
    assert_eq!(
        WarmStartSettings::resolve(None, None, None, 10).build_jobs,
        5
    );
    assert_eq!(
        WarmStartSettings::resolve(None, None, None, 1).build_jobs,
        1
    );
    assert_eq!(
        WarmStartSettings::resolve(None, None, None, 0).build_jobs,
        1
    );
}

/// KT-1742: project setting > global setting > env var > built-in default. The
/// two settings are folded by `task_worker_lane_settings::resolve` into one
/// `configured` bound; the env var only fills what no setting gave.
#[test]
fn the_env_var_only_fills_an_unset_first_build_bound() {
    let env = WarmStartSettings::resolve(None, None, Some("5400"), 10);
    let configured = Some(Duration::from_secs(90 * 60));

    // a setting beats the env var
    assert_eq!(
        env.with_configured_timeout(configured).first_build_timeout,
        Duration::from_secs(90 * 60)
    );
    // no setting: the env var fills it
    assert_eq!(
        env.with_configured_timeout(None).first_build_timeout,
        Duration::from_secs(5400)
    );
    // no setting and no env var: the built-in default
    assert_eq!(
        WarmStartSettings::resolve(None, None, None, 10)
            .with_configured_timeout(None)
            .first_build_timeout,
        DEFAULT_FIRST_BUILD_TIMEOUT
    );
}

#[test]
fn jobs_the_limit_and_the_timeout_are_configurable() {
    let configured = WarmStartSettings::resolve(Some("6"), Some("3"), Some("90"), 10);
    assert_eq!(configured.build_jobs, 6);
    assert_eq!(configured.max_concurrent_builds, 3);
    assert_eq!(configured.first_build_timeout, Duration::from_secs(90));

    let invalid = WarmStartSettings::resolve(Some("0"), Some("many"), Some("-4"), 10);
    assert_eq!(invalid.build_jobs, 5, "a non-positive override is ignored");
    assert_eq!(invalid.max_concurrent_builds, 2);
    assert_eq!(
        WarmStartSettings::resolve(None, None, None, 4).max_concurrent_builds,
        1
    );
    assert_eq!(invalid.first_build_timeout, DEFAULT_FIRST_BUILD_TIMEOUT);
}

/// KT-1742: the default bound must stay above the measured 32 min 56 s of the
/// kronn crate's own two compiles at load 14, or a healthy warm-up is killed.
#[test]
fn the_default_first_build_bound_is_sixty_minutes_and_stays_overridable() {
    let unset = WarmStartSettings::resolve(None, None, None, 10);
    assert_eq!(unset.first_build_timeout, Duration::from_secs(60 * 60));
    assert_eq!(unset.first_build_timeout, DEFAULT_FIRST_BUILD_TIMEOUT);
    let overridden = WarmStartSettings::resolve(None, None, Some("5400"), 10);
    assert_eq!(overridden.first_build_timeout, Duration::from_secs(5400));
}

#[test]
fn the_lane_environment_injects_cargo_build_jobs() {
    let fx = fixture();
    let lane = fx.lane("kt-1250-env", LOCK_A);
    let env = lane.env(&provisioned());
    let jobs = env
        .iter()
        .find(|(name, _)| *name == crate::core::task_worker_env::CARGO_BUILD_JOBS_ENV)
        .and_then(|(_, value)| value.to_str())
        .and_then(|value| value.parse::<u32>().ok());
    assert!(jobs.is_some_and(|jobs| jobs >= 1), "{env:?}");
}

#[test]
fn the_first_build_runs_with_the_jobs_cap_and_the_lane_target() {
    let fx = fixture();
    let lane = fx.lane("kt-1250-jobs", LOCK_A);
    let runner = ScriptedBuild::ok();
    warm(&lane, &runner, &RecordingClone::new(), &BuildGate::new());

    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].program, "cargo");
    // The fixture's manifest has no library target: the whole package is built.
    assert_eq!(calls[0].args, ["test", "--no-run", "--locked", "--offline"]);
    assert_eq!(calls[0].cwd, lane.worktree.join("backend"));
    let env = |name: &str| {
        calls[0]
            .env
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, value)| value.clone())
    };
    assert!(env("CARGO_BUILD_JOBS").is_some());
    assert_eq!(
        env("CARGO_TARGET_DIR"),
        Some(lane.cargo_target_dir.clone().into_os_string())
    );
}

/// KT-1736: a worker's first command is `cargo test --lib <filter>`, so the
/// warm-up builds the lib test binary only — not every `tests/*.rs` binary,
/// which did not fit the 30-minute bound on a loaded host.
#[test]
fn the_first_build_of_a_crate_with_a_library_builds_the_lib_test_binary_only() {
    let fx = fixture();
    let lane = fx.lane("kt-1736-lib", LOCK_A);
    let backend = lane.worktree.join("backend");
    std::fs::create_dir_all(backend.join("src")).unwrap();
    std::fs::write(backend.join("src").join("lib.rs"), "").unwrap();
    let runner = ScriptedBuild::ok();
    warm(&lane, &runner, &RecordingClone::new(), &BuildGate::new());

    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].args,
        ["test", "--lib", "--no-run", "--locked", "--offline"]
    );
}

/// KT-1736: a library at a custom path (`[lib] path = …`) is still a library.
#[test]
fn a_lib_table_in_the_manifest_is_a_library_target() {
    let fx = fixture();
    let lane = fx.lane("kt-1736-lib-table", LOCK_A);
    std::fs::write(
        lane.worktree.join("backend").join("Cargo.toml"),
        "[package]\nname = \"x\"\n\n[lib]\npath = \"core/mod.rs\"\n",
    )
    .unwrap();
    let runner = ScriptedBuild::ok();
    warm(&lane, &runner, &RecordingClone::new(), &BuildGate::new());

    assert!(runner.calls()[0].args.iter().any(|arg| arg == "--lib"));
}

/// KT-1736: on macOS the lane's builds keep clang's intermediate files beside the
/// object file (the OS sandbox grants no per-user temp dir), and every other
/// host's C flags are left alone.
///
/// KT-1742: under the target-scoped names, never a plain `CFLAGS` (a plain one
/// would reach every target), and only for a project that builds C through the
/// `cc` crate: a project whose `Cargo.lock` does not list it keeps its build
/// scripts' fingerprints untouched.
#[test]
fn the_lane_keeps_clang_temp_files_in_the_object_dir_on_macos_for_a_cc_project_only() {
    use crate::core::task_worker_env::{compiler_temp_env_for, MACOS_TARGET_CFLAGS_ENV};

    let expected: Vec<(&str, OsString)> = vec![
        (
            "CFLAGS_aarch64_apple_darwin",
            OsString::from("-save-temps=obj"),
        ),
        (
            "CFLAGS_x86_64_apple_darwin",
            OsString::from("-save-temps=obj"),
        ),
    ];
    assert_eq!(compiler_temp_env_for(true), expected);
    assert_eq!(MACOS_TARGET_CFLAGS_ENV.len(), expected.len());
    assert!(compiler_temp_env_for(false).is_empty());

    // …and the first build gets it through the lane environment, like the worker,
    // when the project's lock lists `cc`.
    let fx = fixture();
    let lane = fx.lane("kt-1736-cflags", LOCK_CC);
    let env = lane.env(&provisioned());
    assert!(
        !env.iter().any(|(name, _)| *name == "CFLAGS"),
        "a plain CFLAGS reaches every target and cannot match the seed's"
    );
    for (name, value) in &expected {
        let got = env.iter().find(|(n, _)| n == name).map(|(_, v)| v.clone());
        if cfg!(target_os = "macos") {
            assert_eq!(got.as_ref(), Some(value), "{name}");
        } else {
            assert!(got.is_none(), "{name}");
        }
    }

    // A project that does not build C through `cc` gets nothing, on any host.
    let plain = fx.lane("kt-1742-no-cc", LOCK_A);
    let env = plain.env(&provisioned());
    assert!(
        !env.iter().any(|(name, _)| name.starts_with("CFLAGS")),
        "{env:?}"
    );
}

/// KT-1633: the lane's first build (a `cargo test --no-run` of the whole
/// graph) reaches the probe runner as a background command, so the runner —
/// the sandboxed one included — starts it behind the priority launcher.
#[test]
fn the_first_build_asks_the_runner_for_background_priority() {
    let fx = fixture();
    let lane = fx.lane("kt-1633-priority", LOCK_A);
    let runner = ScriptedBuild::ok();
    warm(&lane, &runner, &RecordingClone::new(), &BuildGate::new());

    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].priority,
        crate::core::background_priority::Priority::Background
    );
}

// ── Seeding ──────────────────────────────────────────────────────────────

#[test]
fn a_new_lane_is_seeded_with_a_clone_of_the_main_checkout_target() {
    let fx = fixture();
    let source = fx.main_target();
    let lane = fx.lane("kt-1250-new", LOCK_A);
    let clone = RecordingClone::new();
    let runner = ScriptedBuild::ok();

    let record = warm(&lane, &runner, &clone, &BuildGate::new());

    match &record.seed {
        SeedOutcome::Cloned {
            source: from, kind, ..
        } => {
            assert_eq!(from, &source);
            assert_eq!(*kind, SeedSourceKind::MainCheckout);
        }
        other => panic!("expected a clone, got {other:?}"),
    }
    // One clone of `debug/` only — a clone call, never a file-by-file copy of
    // the lane's own target or of the source's markers.
    let calls = clone.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].0, source.join(DEBUG_DIR));
    assert_eq!(
        std::fs::read_to_string(lane.cargo_target_dir.join("debug/deps/libdep.rlib")).unwrap(),
        "main"
    );
    assert!(
        !lane.cargo_target_dir.join(WARM_MARKER).exists()
            || read_marker(&lane.cargo_target_dir).is_some(),
        "the marker is the lane's own"
    );
    let staging_left = std::fs::read_dir(&lane.cargo_target_dir)
        .unwrap()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().contains("seeding"));
    assert!(!staging_left, "the staging directory is renamed away");
    assert_eq!(record.lock_hash, Some(hash_of(LOCK_A)));
}

#[test]
fn a_lane_target_is_never_a_seed_source() {
    // Each worker may write its own lane target and the marker in it, and Kronn
    // builds the seeded lane outside the worker sandbox: a lane target seeding
    // another lane would run what the first worker planted as the host user.
    let fx = fixture();
    // A well-formed, newest, same-lock, same-home lane target: everything the
    // former lane-to-lane seeding looked for.
    let lane_a = fx.warm_lane_target("kt-1200-worker-a", LOCK_A);
    // And a forged one: a marker and a planted artifact written by a worker.
    let forged = fx.target_root().join("wt-kt-1200-forged");
    fx.write_build(&forged, "planted proc-macro");
    std::fs::write(
        forged.join(WARM_MARKER),
        serde_json::to_vec(&WarmMarker {
            lock_hash: hash_of(LOCK_A),
            completed_unix: u64::MAX / 2,
            cargo_home: None,
            roots: Vec::new(),
        })
        .unwrap(),
    )
    .unwrap();
    let lane_b = fx.lane("kt-1250-worker-b", LOCK_A);

    // No main checkout build: with no safe source the lane starts empty.
    let clone = RecordingClone::new();
    let record = warm(&lane_b, &ScriptedBuild::ok(), &clone, &BuildGate::new());
    assert!(
        matches!(record.seed, SeedOutcome::NoSource { .. }),
        "{:?}",
        record.seed
    );
    assert!(clone.calls().is_empty(), "no lane target was cloned");
    assert!(!lane_b.cargo_target_dir.join(DEBUG_DIR).exists());

    // With a main checkout build, that is the source, whatever the lanes hold.
    let main = fx.main_target();
    let lane_c = fx.lane("kt-1250-worker-c", LOCK_A);
    let clone = RecordingClone::new();
    let record = warm(&lane_c, &ScriptedBuild::ok(), &clone, &BuildGate::new());
    match record.seed {
        SeedOutcome::Cloned { source, kind, .. } => {
            assert_eq!(source, main);
            assert_eq!(kind, SeedSourceKind::MainCheckout);
        }
        other => panic!("expected a clone of the main target, got {other:?}"),
    }
    let calls = clone.calls();
    assert_eq!(calls.len(), 1);
    assert!(
        calls[0].0 != lane_a.join(DEBUG_DIR) && calls[0].0 != forged.join(DEBUG_DIR),
        "{calls:?}"
    );
    assert_eq!(
        std::fs::read_to_string(lane_c.cargo_target_dir.join("debug/deps/libdep.rlib")).unwrap(),
        "main",
        "nothing a lane holds reached the new lane"
    );
}

#[test]
fn the_seed_source_is_outside_every_path_the_worker_may_write() {
    let fx = fixture();
    let main = fx.main_target();
    let lane = fx.lane("kt-1250-roots", LOCK_A);
    let source = main.join(DEBUG_DIR);
    assert!(
        lane.write_roots()
            .iter()
            .all(|root| !source.starts_with(root)),
        "{:?} vs {source:?}",
        lane.write_roots()
    );
    let home = HomeKey::of(&lane, &provisioned());
    let candidates = seed_candidates(&lane, &home, &[fx.target_root()]);
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].target, main);
    assert_eq!(candidates[0].kind, SeedSourceKind::MainCheckout);
}

#[test]
fn the_main_checkout_target_is_the_fallback_source() {
    let fx = fixture();
    let main = fx.main_target();
    let lane = fx.lane("kt-1250-main", LOCK_A);
    let clone = RecordingClone::new();

    let record = warm(&lane, &ScriptedBuild::ok(), &clone, &BuildGate::new());

    match record.seed {
        SeedOutcome::Cloned { source, kind, .. } => {
            assert_eq!(source, main);
            assert_eq!(kind, SeedSourceKind::MainCheckout);
        }
        other => panic!("expected a clone of the main target, got {other:?}"),
    }
    // Lane targets nested in `target/` are not dragged along: only `debug/`.
    assert_eq!(clone.calls()[0].0, main.join(DEBUG_DIR));
}

#[test]
fn no_seed_when_the_lock_hash_differs() {
    let fx = fixture();
    fx.warm_lane_target("kt-1200-other-lock", LOCK_B);
    let lane = fx.lane("kt-1250-lock", LOCK_A);
    let clone = RecordingClone::new();

    let record = warm(&lane, &ScriptedBuild::ok(), &clone, &BuildGate::new());

    assert!(
        matches!(record.seed, SeedOutcome::NoSource { .. }),
        "{record:?}"
    );
    assert!(clone.calls().is_empty());
    assert!(!lane.cargo_target_dir.join(DEBUG_DIR).exists());
}

#[test]
fn a_lane_target_without_a_finished_build_is_not_a_source() {
    let fx = fixture();
    // `debug/` exists but no marker: its first build never completed.
    fx.write_build(&fx.target_root().join("wt-kt-1200-unfinished"), "x");
    let lane = fx.lane("kt-1250-unfinished", LOCK_A);
    let clone = RecordingClone::new();

    let record = warm(&lane, &ScriptedBuild::ok(), &clone, &BuildGate::new());

    assert!(matches!(record.seed, SeedOutcome::NoSource { .. }));
    assert!(clone.calls().is_empty());
}

#[test]
fn a_target_being_written_is_never_a_source() {
    let fx = fixture();
    let busy = fx.main_target();
    let lane = fx.lane("kt-1250-busy", LOCK_A);
    // Cargo holds its build lock exclusively for the whole build.
    let building = std::fs::File::create(busy.join(DEBUG_DIR).join(CARGO_BUILD_LOCK)).unwrap();
    FileExt::lock_exclusive(&building).unwrap();
    let clone = RecordingClone::new();

    let record = warm(&lane, &ScriptedBuild::ok(), &clone, &BuildGate::new());
    assert!(
        matches!(record.seed, SeedOutcome::NoSource { .. }),
        "{record:?}"
    );
    assert!(clone.calls().is_empty(), "the busy target was not cloned");

    // Once the build is done the same target is a valid source.
    FileExt::unlock(&building).unwrap();
    let lane = fx.lane("kt-1250-after", LOCK_A);
    let record = warm(&lane, &ScriptedBuild::ok(), &clone, &BuildGate::new());
    assert!(
        matches!(record.seed, SeedOutcome::Cloned { .. }),
        "{record:?}"
    );
}

#[test]
fn a_source_cannot_start_a_build_while_it_is_being_cloned() {
    let fx = fixture();
    let source = fx.main_target();
    let lane = fx.lane("kt-1250-held", LOCK_A);
    let build_could_start = Arc::new(Mutex::new(None));
    let observed = build_could_start.clone();
    let lock_path = source.join(DEBUG_DIR).join(CARGO_BUILD_LOCK);

    let home = HomeKey::of(&lane, &provisioned());
    let (outcome, _, _) = seed_lane(&lane, &home, &[fx.target_root()], &|from, to| {
        let cargo = std::fs::File::open(&lock_path).unwrap();
        *observed.lock().unwrap() = Some(FileExt::try_lock_exclusive(&cargo).is_ok());
        copy_dir(from, to)
    });

    assert!(matches!(outcome, SeedOutcome::Cloned { .. }));
    assert_eq!(*build_could_start.lock().unwrap(), Some(false));
}

/// A unit of the seed as Cargo lays it out, last written `age_days` ago.
fn seed_unit(debug: &Path, hash: &str, age_days: u64) {
    let age = std::time::SystemTime::now() - Duration::from_secs(age_days * 24 * 3600);
    let fingerprint = debug.join(".fingerprint").join(format!("kronn-{hash}"));
    std::fs::create_dir_all(&fingerprint).unwrap();
    std::fs::write(fingerprint.join("test-lib-kronn"), "x").unwrap();
    // The fingerprint Cargo compares: two builds of the same configuration.
    std::fs::write(
        fingerprint.join("test-lib-kronn.json"),
        "{\"rustc\":13462371384788945141,\"features\":\"[\\\"default\\\"]\",\
         \"declared_features\":\"[]\",\"target\":7848994504142944354,\
         \"profile\":11056920130593593451,\"path\":7897662090217625916,\"deps\":[],\
         \"local\":[],\"rustflags\":[],\"config\":9396254390672932401,\"compile_kind\":0}",
    )
    .unwrap();
    for file in ["test-lib-kronn", "test-lib-kronn.json"] {
        crate::core::test_mode::set_fixture_mtime(fingerprint.join(file), age);
    }
    crate::core::test_mode::set_fixture_mtime(&fingerprint, age);
    std::fs::write(debug.join("deps").join(format!("kronn-{hash}")), "bin").unwrap();
}

/// KT-1691 — Cargo never removes an old artifact, so the seed grew to 174 GB of
/// which 91 GB were months-old test binaries, and every lane cloned (and then
/// rewrote part of) all of it. The seed is pruned to its latest build first.
#[test]
fn a_lane_never_clones_stale_seed_artifacts() {
    const STALE: &str = "aaaaaaaaaaaaaaaa";
    const LATEST: &str = "bbbbbbbbbbbbbbbb";
    let fx = fixture();
    let source = fx.main_target();
    let debug = source.join(DEBUG_DIR);
    seed_unit(&debug, STALE, 90);
    seed_unit(&debug, LATEST, 0);
    let lane = fx.lane("kt-1691-slim", LOCK_A);
    let seen_by_the_clone = Arc::new(Mutex::new(Vec::new()));
    let seen = seen_by_the_clone.clone();

    let home = HomeKey::of(&lane, &provisioned());
    let (outcome, _, _) = seed_lane(&lane, &home, &[fx.target_root()], &|from, to| {
        // What the clone is about to take, listed at the moment it takes it.
        let mut names: Vec<String> = std::fs::read_dir(from.join("deps"))
            .unwrap()
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        *seen.lock().unwrap() = names;
        copy_dir(from, to)
    });

    let SeedOutcome::Cloned { pruned, .. } = outcome else {
        panic!("expected a clone, got {outcome:?}");
    };
    assert_eq!(pruned.map(|report| report.removed_units), Some(1));
    let seen = seen_by_the_clone.lock().unwrap().clone();
    assert!(
        !seen.iter().any(|name| name.contains(STALE)),
        "the clone saw a stale artifact: {seen:?}"
    );
    assert!(seen.contains(&format!("kronn-{LATEST}")), "{seen:?}");
    let lane_debug = lane.cargo_target_dir.join(DEBUG_DIR);
    assert!(!lane_debug
        .join("deps")
        .join(format!("kronn-{STALE}"))
        .exists());
    assert!(!lane_debug
        .join(".fingerprint")
        .join(format!("kronn-{STALE}"))
        .exists());
    assert!(lane_debug
        .join("deps")
        .join(format!("kronn-{LATEST}"))
        .exists());
    // The seed itself is slimmed, so the next lane starts from the same.
    assert!(!debug.join("deps").join(format!("kronn-{STALE}")).exists());
    // What was already there (the warm artifact) is untouched.
    assert!(debug.join("deps").join("libdep.rlib").exists());
}

/// ...and never while a build uses it: a busy seed is neither pruned nor cloned.
#[test]
fn a_seed_a_build_is_writing_is_not_pruned() {
    let fx = fixture();
    let source = fx.main_target();
    let debug = source.join(DEBUG_DIR);
    seed_unit(&debug, "aaaaaaaaaaaaaaaa", 90);
    seed_unit(&debug, "bbbbbbbbbbbbbbbb", 0);
    let lane = fx.lane("kt-1691-busy", LOCK_A);
    let building = std::fs::File::open(debug.join(CARGO_BUILD_LOCK)).unwrap();
    FileExt::lock_exclusive(&building).unwrap();
    let clone = RecordingClone::new();

    let record = warm(&lane, &ScriptedBuild::ok(), &clone, &BuildGate::new());

    assert!(matches!(record.seed, SeedOutcome::NoSource { .. }));
    assert!(clone.calls().is_empty());
    assert!(
        debug.join("deps").join("kronn-aaaaaaaaaaaaaaaa").exists(),
        "a seed in use is left exactly as it is"
    );
}

#[test]
fn an_unsupported_clone_leaves_the_target_empty_and_still_builds() {
    let fx = fixture();
    fx.main_target();
    let lane = fx.lane("kt-1250-nocow", LOCK_A);
    let runner = ScriptedBuild::ok();

    let record = warm_lane(
        &lane,
        &provisioned(),
        &settings(),
        &host(),
        &BuildGate::new(),
        &runner,
        &|_, destination| {
            // A half-made destination must not survive the failure.
            std::fs::create_dir_all(destination).unwrap();
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "no reflink here",
            ))
        },
        |_| {},
    );

    match &record.seed {
        SeedOutcome::Unsupported { reason } => assert!(reason.contains("no reflink"), "{reason}"),
        other => panic!("expected the unsupported fallback, got {other:?}"),
    }
    assert!(!lane.cargo_target_dir.join(DEBUG_DIR).exists());
    let leftovers = std::fs::read_dir(&lane.cargo_target_dir)
        .unwrap()
        .flatten()
        .any(|entry| entry.file_name().to_string_lossy().contains("seeding"));
    assert!(!leftovers);
    assert_eq!(runner.calls().len(), 1, "the worker's lane is built cold");
    assert!(matches!(record.first_build, FirstBuild::Succeeded { .. }));
}

#[test]
fn an_existing_debug_directory_is_never_overwritten() {
    let fx = fixture();
    fx.main_target();
    let lane = fx.lane("kt-1250-present", LOCK_A);
    std::fs::create_dir_all(lane.cargo_target_dir.join(DEBUG_DIR)).unwrap();
    let clone = RecordingClone::new();

    let record = warm(&lane, &ScriptedBuild::ok(), &clone, &BuildGate::new());

    assert_eq!(record.seed, SeedOutcome::AlreadyPresent);
    assert!(clone.calls().is_empty());
}

/// GNU `cp --reflink=always` on a file system without reflinks (ext4) makes
/// the directories, then fails on the first file: the clone must remove them.
#[cfg(unix)] // asserts POSIX mode bits, which Windows does not have; runs a POSIX shell script fixture
#[test]
fn a_failed_cp_reflink_leaves_no_partial_tree() {
    let dir = tempfile::tempdir().unwrap();
    let cp = dir.path().join("cp");
    // The last two arguments are the source and the destination.
    crate::core::test_mode::write_executable(
        &cp,
        "#!/bin/sh\nfor last; do :; done\nmkdir -p \"$last/deps\"\n\
         echo \"cp: failed to clone: Operation not supported\" >&2\nexit 1\n",
    );
    let source = dir.path().join("src");
    std::fs::create_dir_all(source.join("deps")).unwrap();
    let destination = dir.path().join("dst");

    let error = cp_reflink_tree(cp.as_os_str(), &source, &destination).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains("not supported"), "{error}");
    assert!(
        !destination.exists(),
        "a failed clone leaves nothing behind"
    );

    // An existing destination is refused, never filled nor removed.
    std::fs::create_dir_all(destination.join("keep")).unwrap();
    let error = cp_reflink_tree(cp.as_os_str(), &source, &destination).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert!(destination.join("keep").is_dir());
}

#[cfg(unix)] // reads unix inode metadata
#[test]
fn clone_tree_is_copy_on_write_not_a_shared_or_a_copied_tree() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("src");
    std::fs::create_dir_all(source.join("deps")).unwrap();
    std::fs::write(source.join("deps").join("lib.rlib"), "original").unwrap();
    let destination = dir.path().join("dst");

    match clone_tree(&source, &destination) {
        Ok(()) => {}
        // The temp dir's file system cannot clone (not APFS / no reflink):
        // the unsupported path is what the seeding fallback test covers.
        Err(error) => {
            eprintln!("clone unsupported on this file system: {error}");
            assert!(
                !destination.exists(),
                "a failed clone leaves nothing behind"
            );
            return;
        }
    }

    let cloned = destination.join("deps").join("lib.rlib");
    let original = source.join("deps").join("lib.rlib");
    assert_eq!(std::fs::read_to_string(&cloned).unwrap(), "original");
    assert_ne!(
        std::fs::metadata(&cloned).unwrap().ino(),
        std::fs::metadata(&original).unwrap().ino(),
        "a clone is its own file, not a hard link"
    );
    std::fs::write(&cloned, "changed in the lane").unwrap();
    assert_eq!(
        std::fs::read_to_string(&original).unwrap(),
        "original",
        "writing the clone never reaches the source"
    );
}

// ── First build, marker and record ───────────────────────────────────────

#[test]
fn a_successful_first_build_writes_the_marker_and_records_its_duration() {
    let fx = fixture();
    let lane = fx.lane("kt-1250-marker", LOCK_A);

    let record = warm(
        &lane,
        &ScriptedBuild::ok(),
        &RecordingClone::new(),
        &BuildGate::new(),
    );

    assert!(matches!(record.first_build, FirstBuild::Succeeded { .. }));
    assert_eq!(record.build_jobs, 3);
    assert_eq!(
        read_marker(&lane.cargo_target_dir).map(|marker| marker.lock_hash),
        Some(hash_of(LOCK_A))
    );
}

#[test]
fn a_failed_or_timed_out_build_is_never_marked_built() {
    let fx = fixture();
    let failed_lane = fx.lane("kt-1250-failed", LOCK_A);
    let failed = warm(
        &failed_lane,
        &ScriptedBuild::with(false, "exited with 101: error[E0432]"),
        &RecordingClone::new(),
        &BuildGate::new(),
    );
    assert!(
        matches!(&failed.first_build, FirstBuild::Failed { detail, .. } if detail.contains("E0432")),
        "{failed:?}"
    );
    // KT-1742: the failure is remembered per root (so a relaunch does not run it
    // again), never as a build that succeeded.
    let marker = read_marker(&failed_lane.cargo_target_dir).expect("the failure is recorded");
    assert_eq!(marker.roots.len(), 1);
    assert!(matches!(marker.roots[0].state, RootState::Failed { .. }));

    // Another lock: the first lane's failure is cached for LOCK_A (KT-1742).
    let slow_lane = fx.lane("kt-1250-slow", LOCK_B);
    let slow = warm(
        &slow_lane,
        &ScriptedBuild::with(false, "timed out after 60s"),
        &RecordingClone::new(),
        &BuildGate::new(),
    );
    assert!(
        matches!(slow.first_build, FirstBuild::TimedOut { .. }),
        "{slow:?}"
    );
    assert!(read_marker(&slow_lane.cargo_target_dir).is_none());
}

#[test]
fn a_relaunched_lane_that_is_already_built_is_not_built_again() {
    let fx = fixture();
    let lane = fx.lane("kt-1250-relaunch", LOCK_A);
    let first = ScriptedBuild::ok();
    warm(&lane, &first, &RecordingClone::new(), &BuildGate::new());
    // The first build left a profile directory behind (as a real one does).
    std::fs::create_dir_all(lane.cargo_target_dir.join(DEBUG_DIR)).unwrap();

    let second = ScriptedBuild::ok();
    let record = warm(&lane, &second, &RecordingClone::new(), &BuildGate::new());

    assert!(second.calls().is_empty());
    assert!(matches!(record.first_build, FirstBuild::Skipped { .. }));
}

#[test]
fn a_changed_lock_rebuilds_even_in_a_marked_lane() {
    let fx = fixture();
    let lane = fx.lane("kt-1250-relock", LOCK_A);
    warm(
        &lane,
        &ScriptedBuild::ok(),
        &RecordingClone::new(),
        &BuildGate::new(),
    );
    std::fs::create_dir_all(lane.cargo_target_dir.join(DEBUG_DIR)).unwrap();
    std::fs::write(lane.worktree.join("backend").join("Cargo.lock"), LOCK_B).unwrap();

    let runner = ScriptedBuild::ok();
    warm(&lane, &runner, &RecordingClone::new(), &BuildGate::new());

    assert_eq!(runner.calls().len(), 1);
    assert_eq!(
        read_marker(&lane.cargo_target_dir).map(|marker| marker.lock_hash),
        Some(hash_of(LOCK_B))
    );
}

#[test]
fn a_worktree_without_a_crate_is_not_applicable() {
    let fx = fixture();
    let worktree = fx.repo.join(".kronn/worktrees/task-kt-1250-nocrate");
    std::fs::create_dir_all(&worktree).unwrap();
    let lane = WorkerLane::for_worktree(&worktree).unwrap();
    let runner = ScriptedBuild::ok();

    let record = warm(&lane, &runner, &RecordingClone::new(), &BuildGate::new());

    assert!(matches!(record.seed, SeedOutcome::NotApplicable { .. }));
    assert!(runner.calls().is_empty());
}

#[test]
fn the_warm_start_record_roundtrips_as_json() {
    let record = WarmStartRecord {
        lock_hash: Some("abc".into()),
        seed: SeedOutcome::Cloned {
            source: PathBuf::from("/repo/target"),
            kind: SeedSourceKind::MainCheckout,
            clone_ms: 12,
            pruned: None,
            aligned: None,
        },
        build_jobs: 4,
        first_build: FirstBuild::Succeeded {
            duration_ms: 90_000,
        },
        queued_ms: 5,
        provision_ms: Some(7),
        seed_ms: Some(13),
        crates: Vec::new(),
        skipped_by_validations: None,
        warm_plan: None,
        integration_seed: None,
        seed_portability: None,
        relocation: Some(RelocationReport {
            files: 2,
            from: vec!["/seed/build-1-2-3/target".to_owned()],
            dropped: 1,
            dropped_sample: vec!["aws-lc-sys-1a2b".into()],
            duration_ms: 4,
            reason: None,
            note: None,
        }),
        relocation_status: Some(WarmingRelocationStatus::Relocated),
    };
    let json = serde_json::to_value(&record).unwrap();
    assert_eq!(json["seed"]["outcome"], "cloned");
    assert_eq!(json["first_build"]["outcome"], "succeeded");
    assert_eq!(
        serde_json::from_value::<WarmStartRecord>(json).unwrap(),
        record
    );

    let cancelled = serde_json::to_value(FirstBuild::Cancelled { duration_ms: 7 }).unwrap();
    assert_eq!(cancelled["outcome"], "cancelled");
}

#[test]
fn a_warm_start_row_journalled_before_the_timings_still_reads() {
    // KT-1637: `provision_ms` and `seed_ms` were added; older rows have neither.
    let record: WarmStartRecord = serde_json::from_value(serde_json::json!({
        "lock_hash": "abc",
        "seed": { "outcome": "already_present" },
        "build_jobs": 4,
        "first_build": { "outcome": "succeeded", "duration_ms": 1 },
        "queued_ms": 2
    }))
    .unwrap();
    assert_eq!((record.provision_ms, record.seed_ms), (None, None));
    // An old row cannot say how long it provisioned or seeded: the breakdown
    // leaves both out rather than reporting 0 ms.
    use crate::models::WarmingStepKind as Step;
    assert_eq!(
        record.timed_steps(),
        vec![(Step::GateWait, 2), (Step::FirstBuild, 1)]
    );
}

fn timed(first_build: FirstBuild, queued_ms: u64) -> WarmStartRecord {
    WarmStartRecord {
        lock_hash: Some("abc".into()),
        seed: SeedOutcome::Cloned {
            source: PathBuf::from("/repo/target"),
            kind: SeedSourceKind::MainCheckout,
            clone_ms: 30,
            pruned: None,
            aligned: None,
        },
        build_jobs: 4,
        first_build,
        queued_ms,
        provision_ms: Some(11),
        seed_ms: Some(35),
        crates: Vec::new(),
        skipped_by_validations: None,
        warm_plan: None,
        integration_seed: None,
        seed_portability: None,
        relocation: None,
        relocation_status: None,
    }
}

#[test]
fn a_built_lane_reports_each_warming_step_in_run_order() {
    use crate::models::WarmingStepKind as Step;
    let record = timed(FirstBuild::Succeeded { duration_ms: 400 }, 20);
    assert_eq!(
        record.timed_steps(),
        vec![
            (Step::LaneProvision, 11),
            (Step::SeedClone, 35),
            (Step::GateWait, 20),
            (Step::FirstBuild, 400),
        ]
    );
}

#[test]
fn a_step_that_did_not_run_is_absent_not_zero() {
    use crate::models::WarmingStepKind as Step;
    // Already built: no queue, no build, but the lane was still provisioned.
    let built = timed(
        FirstBuild::Skipped {
            reason: "already built".into(),
        },
        0,
    );
    assert_eq!(
        built.timed_steps(),
        vec![(Step::LaneProvision, 11), (Step::SeedClone, 35)]
    );
    // A queue that never drained spent its wait, and never built.
    let gave_up = timed(
        FirstBuild::Skipped {
            reason: "no slot".into(),
        },
        1_800_000,
    );
    assert!(gave_up.timed_steps().contains(&(Step::GateWait, 1_800_000)));
    assert!(!gave_up
        .timed_steps()
        .iter()
        .any(|(step, _)| *step == Step::FirstBuild));
    // Cancelled while queued: it never started compiling.
    let cancelled = timed(FirstBuild::Cancelled { duration_ms: 0 }, 5);
    assert!(!cancelled
        .timed_steps()
        .iter()
        .any(|(step, _)| *step == Step::FirstBuild));
    // Nothing prepared, nothing seeded, nothing provisioned.
    let none = WarmStartRecord::not_applicable("no Cargo.toml", 4);
    assert!(none.timed_steps().is_empty());
    // No warm target to clone from: no seed step either, even though the lane
    // was provisioned.
    let mut no_source = timed(FirstBuild::Succeeded { duration_ms: 9 }, 0);
    no_source.seed = SeedOutcome::NoSource {
        reason: "no warm target".into(),
    };
    assert!(!no_source
        .timed_steps()
        .iter()
        .any(|(step, _)| *step == Step::SeedClone));
    assert!(no_source.timed_steps().contains(&(Step::LaneProvision, 11)));
}

/// KT-2244 — the relocation runs within the seed time: its own step, told
/// apart from the clone, right after it.
#[test]
fn a_warm_up_that_relocated_its_outputs_says_so_in_its_steps() {
    use crate::models::WarmingStepKind as Step;
    let mut record = timed(FirstBuild::Succeeded { duration_ms: 400 }, 20);
    record.relocation = Some(RelocationReport {
        files: 3,
        duration_ms: 5,
        ..RelocationReport::default()
    });
    assert_eq!(
        record.timed_steps(),
        vec![
            (Step::LaneProvision, 11),
            (Step::SeedClone, 30),
            (Step::OutputRelocation, 5),
            (Step::GateWait, 20),
            (Step::FirstBuild, 400),
        ]
    );
}

#[test]
fn a_row_journalled_before_seed_ms_falls_back_to_its_clone_time() {
    use crate::models::WarmingStepKind as Step;
    let mut record = timed(FirstBuild::Succeeded { duration_ms: 1 }, 0);
    record.seed_ms = None;
    assert!(record.timed_steps().contains(&(Step::SeedClone, 30)));
}

#[test]
fn a_journal_row_from_the_lane_seeding_era_still_reads() {
    let old: SeedOutcome = serde_json::from_value(serde_json::json!({
        "outcome": "cloned",
        "source": "/repo/target/wt-old",
        "kind": "lane",
        "clone_ms": 3
    }))
    .unwrap();
    assert!(matches!(
        old,
        SeedOutcome::Cloned {
            kind: SeedSourceKind::Retired,
            ..
        }
    ));
}

// ── Host gate ────────────────────────────────────────────────────────────

#[test]
fn the_gate_never_lets_more_than_the_limit_run() {
    let gate = BuildGate::new();
    let first = gate.try_acquire(2).expect("first slot");
    let second = gate.try_acquire(2).expect("second slot");
    assert!(gate.try_acquire(2).is_none(), "the third is refused");
    assert_eq!(gate.running(), 2);
    drop(first);
    assert!(gate.try_acquire(2).is_some());
    drop(second);
}

/// KT-2226 review — a warm-up thread its launch gave up on may never return,
/// and with it the slot it holds: forfeiting its lease frees that slot for the
/// other lanes at once, and the permit's own late drop frees nothing twice.
#[test]
fn a_given_up_thread_s_build_slot_is_freed_once() {
    use crate::core::warm_beacon::{self, Lease};
    let gate = Arc::new(BuildGate::new());
    let lease = Lease::new("gate-forfeit-execution", 1);
    let (held_tx, held_rx) = mpsc::channel();
    let (wake_tx, wake_rx) = mpsc::channel::<()>();
    let stuck = std::thread::spawn({
        let gate = gate.clone();
        let lease = lease.clone();
        move || {
            let _bound = warm_beacon::bind_thread(&lease);
            let permit = gate.try_acquire(1).expect("the stuck build's slot");
            held_tx.send(()).unwrap();
            wake_rx.recv().unwrap();
            drop(permit);
        }
    });
    held_rx.recv().unwrap();
    // A permit taken on another thread is no business of that lease.
    let other = gate.try_acquire(2).expect("another lane's slot");
    assert_eq!(gate.running(), 2);

    assert_eq!(gate.forfeit(lease.id()), 1);
    assert_eq!(gate.running(), 1, "the stuck thread's slot is free");
    let next = gate.try_acquire(2).expect("a lane takes the freed slot");
    assert_eq!(gate.forfeit(lease.id()), 0, "nothing left to forfeit");

    // The stuck thread returns at last: its permit frees nothing more.
    wake_tx.send(()).unwrap();
    stuck.join().unwrap();
    assert_eq!(gate.running(), 2);
    drop(other);
    drop(next);
    assert_eq!(gate.running(), 0);
}

#[test]
fn the_extra_worker_queues_says_so_and_runs_when_a_slot_frees() {
    let gate = Arc::new(BuildGate::new());
    let held = gate.try_acquire(1).expect("the running build");
    let announced = Arc::new(AtomicUsize::new(0));
    let (done_tx, done_rx) = mpsc::channel();

    let waiter = {
        let gate = gate.clone();
        let announced = announced.clone();
        std::thread::spawn(move || {
            let _permit = gate.acquire(1, |ahead| {
                announced.store(ahead, Ordering::SeqCst);
            });
            done_tx.send(()).unwrap();
        })
    };

    // It said it was queued, and has not started.
    let deadline = Instant::now() + Duration::from_secs(60);
    while announced.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(announced.load(Ordering::SeqCst), 1, "one build ahead");
    assert!(
        done_rx.recv_timeout(Duration::from_millis(150)).is_err(),
        "the extra worker waits while the slot is taken"
    );

    drop(held);
    done_rx
        .recv_timeout(Duration::from_secs(60))
        .expect("the queued worker starts once the slot frees");
    waiter.join().unwrap();
    assert_eq!(gate.running(), 0);
}

#[test]
fn a_second_lane_waits_for_the_first_build_and_reports_the_queue() {
    let fx = fixture();
    let first_lane = fx.lane("kt-1250-first", LOCK_A);
    let second_lane = fx.lane("kt-1250-second", LOCK_A);
    let gate = Arc::new(BuildGate::new());
    let settings = WarmStartSettings::resolve(Some("2"), Some("1"), Some("60"), 8);

    // The first build blocks inside the runner until released.
    struct BlockingRunner {
        started: mpsc::Sender<()>,
        release: Mutex<mpsc::Receiver<()>>,
        builds: AtomicUsize,
    }
    impl ProbeRunner for BlockingRunner {
        fn run(&self, _: &ProbeCommand) -> ProbeOutcome {
            if self.builds.fetch_add(1, Ordering::SeqCst) == 0 {
                self.started.send(()).unwrap();
                let _ = self.release.lock().unwrap().recv();
            }
            ProbeOutcome {
                success: true,
                detail: String::new(),
            }
        }
    }
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let runner = Arc::new(BlockingRunner {
        started: started_tx,
        release: Mutex::new(release_rx),
        builds: AtomicUsize::new(0),
    });

    let first = {
        let (gate, runner, settings) = (gate.clone(), runner.clone(), settings);
        std::thread::spawn(move || {
            warm_lane(
                &first_lane,
                &provisioned(),
                &settings,
                &host(),
                &gate,
                runner.as_ref(),
                &|_, _| Err(io::Error::from(io::ErrorKind::Unsupported)),
                |_| {},
            )
        })
    };
    started_rx
        .recv_timeout(Duration::from_secs(60))
        .expect("the first build is running");

    let queued = Arc::new(AtomicUsize::new(0));
    let second = {
        let (gate, runner, settings, queued) =
            (gate.clone(), runner.clone(), settings, queued.clone());
        std::thread::spawn(move || {
            warm_lane(
                &second_lane,
                &provisioned(),
                &settings,
                &host(),
                &gate,
                runner.as_ref(),
                &|_, _| Err(io::Error::from(io::ErrorKind::Unsupported)),
                |ahead| queued.store(ahead, Ordering::SeqCst),
            )
        })
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while queued.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(queued.load(Ordering::SeqCst), 1, "the second lane queued");
    assert_eq!(
        runner.builds.load(Ordering::SeqCst),
        1,
        "the second build has not started"
    );

    release_tx.send(()).unwrap();
    let first = first.join().unwrap();
    let second = second.join().unwrap();
    assert_eq!(runner.builds.load(Ordering::SeqCst), 2);
    assert_eq!(first.queued_ms, 0);
    assert!(matches!(second.first_build, FirstBuild::Succeeded { .. }));
    assert_eq!(gate.running(), 0);
}

#[test]
fn a_lane_under_a_private_cargo_home_is_not_seeded_from_the_main_target() {
    // Cargo fingerprints a registry crate by the absolute path of its sources:
    // a clone of a target built under the host's CARGO_HOME recompiles every
    // dependency under another one, so cloning it would cost and gain nothing.
    let fx = fixture();
    fx.main_target();
    let lane = fx.lane("kt-1250-private", LOCK_A);
    let clone = RecordingClone::new();

    let record = warm_under(
        &lane,
        &provisioned_with_home(None),
        &ScriptedBuild::ok(),
        &clone,
    );

    assert!(
        matches!(record.seed, SeedOutcome::NoSource { .. }),
        "{:?}",
        record.seed
    );
    assert!(clone.calls().is_empty(), "nothing was cloned");
}

#[test]
fn a_lane_under_the_host_cargo_home_is_seeded_from_the_main_target() {
    let fx = fixture();
    let main = fx.main_target();
    let lane = fx.lane("kt-1250-shared", LOCK_A);
    let clone = RecordingClone::new();

    let record = warm_under(
        &lane,
        &provisioned_with_home(Some(Path::new("/host/.cargo"))),
        &ScriptedBuild::ok(),
        &clone,
    );

    match record.seed {
        SeedOutcome::Cloned { source, kind, .. } => {
            assert_eq!(source, main);
            assert_eq!(kind, SeedSourceKind::MainCheckout);
        }
        other => panic!("expected a clone of the main target, got {other:?}"),
    }
}

#[test]
fn a_warmed_lane_records_its_cargo_home_and_seeds_no_other_lane() {
    let fx = fixture();
    let host = Path::new("/host/.cargo");
    let ok = ScriptedBuild::ok();

    let first = fx.lane("kt-1250-a", LOCK_A);
    fx.write_build(&first.cargo_target_dir, "a");
    let built = warm_under(
        &first,
        &provisioned_with_home(Some(host)),
        &ok,
        &RecordingClone::new(),
    );
    assert!(matches!(built.first_build, FirstBuild::Succeeded { .. }));
    assert_eq!(
        read_marker(&first.cargo_target_dir)
            .unwrap()
            .cargo_home
            .as_deref(),
        Some(host),
        "the marker records the home the build ran under"
    );

    // Even a lane that just finished a build under the very same home, for the
    // very same lock, seeds nobody: lane targets are worker-writable.
    let same_home = fx.lane("kt-1250-b", LOCK_A);
    let clone = RecordingClone::new();
    let unseeded = warm_under(&same_home, &provisioned_with_home(Some(host)), &ok, &clone);
    assert!(
        matches!(unseeded.seed, SeedOutcome::NoSource { .. }),
        "{:?}",
        unseeded.seed
    );
    assert!(clone.calls().is_empty());
}

#[test]
fn a_bounded_wait_gives_up_when_the_gate_never_drains_and_runs_when_it_does() {
    let gate = BuildGate::new();
    let held = gate.try_acquire(1).expect("the running build");

    let never = CancellationToken::new();
    let mut announced = None;
    let refused = gate.acquire_within(
        std::path::Path::new("."),
        1,
        Duration::from_millis(50),
        &never,
        |ahead| announced = Some(ahead),
    );
    assert!(
        matches!(refused, GateWait::TimedOut),
        "a full gate refuses after the bound"
    );
    assert_eq!(announced, Some(1), "it still said it was queued");
    assert_eq!(gate.running(), 1, "a refused wait takes no slot");

    drop(held);
    let granted = gate.acquire_within(
        std::path::Path::new("."),
        1,
        Duration::from_millis(50),
        &never,
        |_| {},
    );
    assert!(
        matches!(granted, GateWait::Acquired(_)),
        "a free gate grants at once"
    );
    assert_eq!(gate.running(), 1);
}

#[test]
fn cancelling_a_queued_first_build_leaves_the_gate_without_taking_a_slot() {
    let fx = fixture();
    let lane = fx.lane("kt-1250-cancel-queued", LOCK_A);
    let gate = Arc::new(BuildGate::new());
    let _held = gate.try_acquire(1).expect("the running build");
    let runner = Arc::new(ScriptedBuild::ok());
    let settings = WarmStartSettings::resolve(Some("2"), Some("1"), Some("600"), 8);
    let cancel = CancellationToken::new();
    let (queued_tx, queued_rx) = mpsc::channel();

    let waiter = {
        let (gate, runner, cancel) = (gate.clone(), runner.clone(), cancel.clone());
        std::thread::spawn(move || {
            warm_lane_cancellable(
                &lane,
                &provisioned(),
                &settings,
                &host(),
                &gate,
                runner.as_ref(),
                &|_, _| Err(io::Error::from(io::ErrorKind::Unsupported)),
                &cancel,
                |ahead| queued_tx.send(ahead).unwrap(),
            )
        })
    };
    queued_rx
        .recv_timeout(Duration::from_secs(60))
        .expect("the second build queued behind the running one");
    let cancelled_at = Instant::now();
    cancel.cancel();
    let record = waiter.join().unwrap();

    assert!(
        cancelled_at.elapsed() < Duration::from_secs(60),
        "the queue wait ended with the cancel, not with its 600s bound"
    );
    assert!(
        matches!(record.first_build, FirstBuild::Cancelled { .. }),
        "{record:?}"
    );
    assert!(runner.calls().is_empty(), "the queued build never started");
    assert_eq!(gate.running(), 1, "only the running build holds a slot");
}

#[test]
fn cancelling_a_running_first_build_stops_it_and_frees_its_slot() {
    let fx = fixture();
    let lane = fx.lane("kt-1250-cancel-running", LOCK_A);
    let gate = Arc::new(BuildGate::new());
    let settings = WarmStartSettings::resolve(Some("2"), Some("1"), Some("600"), 8);
    let cancel = CancellationToken::new();

    /// A build that runs until its cancellation fires.
    struct UntilCancelled {
        started: mpsc::Sender<()>,
    }
    impl ProbeRunner for UntilCancelled {
        fn run(&self, _: &ProbeCommand) -> ProbeOutcome {
            panic!("the first build must go through run_cancellable");
        }

        fn run_cancellable(&self, _: &ProbeCommand, cancel: &CancellationToken) -> ProbeOutcome {
            self.started.send(()).unwrap();
            while !cancel.is_cancelled() {
                std::thread::sleep(Duration::from_millis(5));
            }
            ProbeOutcome {
                success: false,
                detail: "cancelled".into(),
            }
        }
    }
    let (started_tx, started_rx) = mpsc::channel();
    let runner = Arc::new(UntilCancelled {
        started: started_tx,
    });

    let build = {
        let (gate, runner, cancel, lane) =
            (gate.clone(), runner.clone(), cancel.clone(), lane.clone());
        std::thread::spawn(move || {
            warm_lane_cancellable(
                &lane,
                &provisioned(),
                &settings,
                &host(),
                &gate,
                runner.as_ref(),
                &|_, _| Err(io::Error::from(io::ErrorKind::Unsupported)),
                &cancel,
                |_| {},
            )
        })
    };
    started_rx
        .recv_timeout(Duration::from_secs(60))
        .expect("the first build is running");
    assert_eq!(gate.running(), 1);

    cancel.cancel();
    let record = build.join().unwrap();

    assert!(
        matches!(record.first_build, FirstBuild::Cancelled { .. }),
        "{record:?}"
    );
    assert_eq!(gate.running(), 0, "the slot is free again");
    assert!(
        read_marker(&lane.cargo_target_dir).is_none(),
        "a cancelled build is never marked warm"
    );
    // The freed slot is usable at once by the next worker.
    assert!(gate.try_acquire(1).is_some());
}

#[cfg(unix)] // runs a POSIX shell script fixture; relies on POSIX process groups and signals
#[test]
fn the_process_runner_kills_a_cancelled_build_and_what_it_started() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("grandchild.pid");
    // A shell (standing for cargo) that starts a long-lived child (rustc).
    let script = format!("sleep 300 & echo $! > '{}'; wait", pid_file.display());
    let probe = ProbeCommand {
        program: "sh".into(),
        args: vec!["-c".into(), script],
        cwd: dir.path().to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(120),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    };
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let watcher = {
        let pid_file = pid_file.clone();
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(60);
            while !pid_file.exists() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            trigger.cancel();
        })
    };

    let started = Instant::now();
    let outcome = crate::core::task_worker_env::ProcessProbeRunner.run_cancellable(&probe, &cancel);
    watcher.join().unwrap();

    assert!(!outcome.success);
    assert_eq!(outcome.detail, "cancelled");
    // Ended by the cancel, not by the probe's 120 s timeout.
    assert!(started.elapsed() < Duration::from_secs(90));
    let grandchild: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut alive = true;
    for _ in 0..100 {
        // SAFETY: signal 0 only probes whether the pid exists.
        alive = unsafe { libc::kill(grandchild, 0) } == 0;
        if !alive {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!alive, "the build's own child was killed with it");
}

/// KT-2260 — the wait has its own bound (the seed's, then a first build's, plus
/// the grace); a lane that reaches it fails with that reason and is not built cold.
#[test]
fn a_worker_stuck_behind_a_full_gate_fails_at_the_wait_s_own_bound_unbuilt() {
    let fx = fixture();
    let lane = fx.lane("kt-1250-stuck", LOCK_A);
    let gate = BuildGate::new();
    let _held = gate.try_acquire(1).expect("the running build");
    let runner = ScriptedBuild::ok();
    let settings = WarmStartSettings::resolve(Some("2"), Some("1"), Some("1"), 8);
    // A seed measured at 100 ms: its bound is 150 ms, the wait's 1.15 s and
    // the grace, which the test leaves out.
    let seed = integration_seed::SeedLayout::of(&fx.repo, "integ");
    std::fs::create_dir_all(&seed.root).unwrap();
    integration_seed::record_measure(&seed, Duration::from_millis(100));
    let seed_bound = integration_seed::build_bound(&seed);
    assert_eq!(seed_bound, Duration::from_millis(150));
    assert_eq!(
        slot_wait(&settings, seed_bound),
        Duration::from_millis(1150) + warm_beacon::WARM_STALL_GRACE
    );
    let main = lane.main_checkout.as_ref().expect("a managed lane");
    test_slot_waits()
        .lock()
        .unwrap()
        .insert(main.canonicalize().unwrap(), Duration::from_millis(1150));
    let seed_runner = SeedRunner {
        mechanism: Arc::new(|| Ok(crate::core::task_worker_sandbox::Mechanism::Seatbelt)),
        inner: Arc::new(NeverRuns),
    };
    let host = WarmHost {
        integration_seed: Some(IntegrationSeedHost {
            repo: fx.repo.clone(),
            branch: "integ".into(),
            runner: &seed_runner,
            fetch: None,
        }),
        ..host()
    };

    let started = Instant::now();
    let record = warm_lane(
        &lane,
        &provisioned(),
        &settings,
        &host,
        &gate,
        &runner,
        &|_, _| Err(io::Error::from(io::ErrorKind::Unsupported)),
        |_| {},
    );

    let waited = started.elapsed();
    assert!(waited >= Duration::from_millis(1150), "{waited:?}");
    assert!(waited < Duration::from_secs(120));
    let FirstBuild::WaitExceeded { detail, .. } = &record.first_build else {
        panic!("{record:?}");
    };
    assert!(detail.starts_with(WAIT_EXCEEDED), "{detail}");
    assert!(runner.calls().is_empty(), "no build ran outside the gate");
    assert!(
        read_marker(&lane.cargo_target_dir).is_none(),
        "an unbuilt lane is never marked warm"
    );
}

#[test]
fn a_first_build_is_pending_only_for_a_lock_that_is_not_already_built() {
    let fx = fixture();
    let lane = fx.lane("kt-1250-pending", LOCK_A);
    assert!(first_build_pending(&lane.worktree, &[]));

    fx.write_build(&lane.cargo_target_dir, "built");
    write_marker(
        &lane,
        &hash_of(LOCK_A),
        &HomeKey::of(&lane, &provisioned()),
        Vec::new(),
    )
    .unwrap();
    assert!(
        !first_build_pending(&lane.worktree, &[]),
        "a lane built for this lock has nothing left to build"
    );

    std::fs::write(lane.worktree.join("backend").join("Cargo.lock"), LOCK_B).unwrap();
    assert!(
        first_build_pending(&lane.worktree, &[]),
        "a changed lock needs a build again"
    );

    let none = fx.repo.join("no-crate");
    std::fs::create_dir_all(&none).unwrap();
    assert!(!first_build_pending(&none, &[]), "no crate, no first build");
}

// ── KT-1742: seed alignment, nested crates, projects that are not Cargo ones ──

use crate::core::task_worker_seed_align::SEED_STAMP;

const CC_ENV: &str = "CFLAGS_test_target";
const CC_FLAG: &str = "-save-temps=obj";

fn cc_env() -> Vec<(String, String)> {
    vec![(CC_ENV.to_string(), CC_FLAG.to_string())]
}

/// Where a crate builds in a main checkout whose crate has no `.cargo/config.toml`:
/// its own `target/` (what `cargo metadata` answers; Cargo itself is not run).
fn main_metadata(manifest_dir: &Path) -> Result<CargoMetadata, String> {
    Ok(CargoMetadata {
        target_directory: manifest_dir.join("target"),
        workspace_root: manifest_dir.to_path_buf(),
    })
}

fn aligned_host(seed_runner: &dyn ProbeRunner) -> WarmHost<'_> {
    WarmHost {
        seed_alignment: true,
        compiler_env: cc_env(),
        first_build_command: None,
        rust_roots: None,
        metadata: &main_metadata,
        seed_runner,
        lock_wait: Duration::from_millis(150),
        plan: None,
        integration_seed: None,
    }
}

impl Fixture {
    /// A lane whose worktree holds a Rust crate at each `(dir, lock)`.
    fn crate_lane(&self, name: &str, crates: &[(&str, &str)]) -> WorkerLane {
        let worktree = self
            .repo
            .join(".kronn")
            .join("worktrees")
            .join(format!("task-{name}"));
        for (rel, lock) in crates {
            let dir = worktree.join(rel);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("Cargo.toml"), "").unwrap();
            std::fs::write(dir.join("Cargo.lock"), lock).unwrap();
        }
        WorkerLane::for_worktree(&worktree).unwrap()
    }

    /// The same crate in the main checkout, with a build in the crate's own
    /// `target/`. Returns that target.
    fn main_crate(&self, rel: &str, lock: &str) -> PathBuf {
        let dir = self.repo.join(rel);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        std::fs::write(dir.join("Cargo.lock"), lock).unwrap();
        let target = dir.join("target");
        self.write_build(&target, "main");
        target
    }

    /// A worktree with no Cargo workspace at all (a PHP / JavaScript project).
    fn plain_lane(&self, name: &str) -> WorkerLane {
        let worktree = self
            .repo
            .join(".kronn")
            .join("worktrees")
            .join(format!("task-{name}"));
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::write(worktree.join("package.json"), "{}").unwrap();
        WorkerLane::for_worktree(&worktree).unwrap()
    }
}

fn warm_with(
    lane: &WorkerLane,
    host: &WarmHost<'_>,
    runner: &dyn ProbeRunner,
    clone: &RecordingClone,
) -> WarmStartRecord {
    warm_lane(
        lane,
        &provisioned(),
        &settings(),
        host,
        &BuildGate::new(),
        runner,
        &|source, destination| clone.call(source, destination),
        |_| {},
    )
}

fn env_of(call: &ProbeCommand, name: &str) -> Option<OsString> {
    call.env
        .iter()
        .find(|(candidate, _)| candidate == name)
        .map(|(_, value)| value.clone())
}

/// KT-1742: a project that is NOT Kronn (a crate in `redis-flush/`, its own
/// `target/`, no repository-level Cargo config) gets its seed built once with the
/// lane's C-flag environment, then cloned; the next lane finds the stamp and
/// rebuilds nothing; a changed `Cargo.lock` of the main checkout aligns it again.
#[test]
fn a_project_that_is_not_kronn_gets_its_seed_aligned_once_and_the_next_lane_reuses_it() {
    let fx = fixture();
    let target = fx.main_crate("redis-flush", LOCK_CC);
    let seed_build = ScriptedBuild::ok();
    let host = aligned_host(&seed_build);
    let first_build = ScriptedBuild::ok();

    let first = fx.crate_lane("kt-1742-a", &[("redis-flush", LOCK_CC)]);
    let record = warm_with(&first, &host, &first_build, &RecordingClone::new());

    let SeedOutcome::Cloned {
        source, aligned, ..
    } = &record.seed
    else {
        panic!("expected a clone, got {record:?}");
    };
    assert_eq!(source, &target, "the seed is the crate's own target");
    assert!(
        matches!(aligned, Some(SeedAlignment::Aligned { rebuilt: true, .. })),
        "{aligned:?}"
    );
    let calls = seed_build.calls();
    assert_eq!(calls.len(), 1, "one seed build");
    assert_eq!(calls[0].program, "cargo");
    // KT-1727 — the seed is built with the lane's own first build, never `cargo build`.
    assert_eq!(
        calls[0].args,
        first_build_args(&fx.repo.join("redis-flush"))
    );
    assert_eq!(calls[0].args[0], "test");
    assert_eq!(calls[0].cwd, fx.repo.join("redis-flush"));
    assert_eq!(env_of(&calls[0], CC_ENV), Some(OsString::from(CC_FLAG)));
    assert_eq!(
        env_of(&calls[0], "CARGO_TARGET_DIR"),
        Some(target.clone().into_os_string()),
        "the build writes the seed's own target, not the lane's"
    );
    assert!(
        env_of(&calls[0], "KRONN_PORT").is_none(),
        "nothing of the lane's ports or data reaches the owner's build"
    );
    assert!(
        target.join(SEED_STAMP).is_file(),
        "the stamp beside the seed"
    );
    // The lane's own build agrees with the seed's environment by construction.
    let lane_calls = first_build.calls();
    assert_eq!(lane_calls.len(), 1);
    assert_eq!(
        env_of(&lane_calls[0], CC_ENV),
        Some(OsString::from(CC_FLAG)),
        "the first build runs with the seed's compiler environment"
    );
    assert_eq!(lane_calls[0].cwd, first.worktree.join("redis-flush"));

    // A second lane of the project reuses the aligned seed: no build.
    let second = fx.crate_lane("kt-1742-b", &[("redis-flush", LOCK_CC)]);
    let record = warm_with(&second, &host, &ScriptedBuild::ok(), &RecordingClone::new());
    assert_eq!(
        record.crates[0].seed_aligned,
        SeedAlignment::Aligned {
            rebuilt: false,
            build_ms: 0
        }
    );
    assert_eq!(seed_build.calls().len(), 1, "the stamp matched: no rebuild");

    // The main checkout moved on to another Cargo.lock: aligned again.
    std::fs::write(
        fx.repo.join("redis-flush").join("Cargo.lock"),
        format!("{LOCK_CC}\n[[package]]\nname = \"extra\"\nversion = \"1.0.0\"\n"),
    )
    .unwrap();
    let third = fx.crate_lane("kt-1742-c", &[("redis-flush", LOCK_CC)]);
    let record = warm_with(&third, &host, &ScriptedBuild::ok(), &RecordingClone::new());
    assert!(
        matches!(
            record.crates[0].seed_aligned,
            SeedAlignment::Aligned { rebuilt: true, .. }
        ),
        "{:?}",
        record.crates[0].seed_aligned
    );
    assert_eq!(
        seed_build.calls().len(),
        2,
        "a changed lock aligns once more"
    );
}

/// KT-1742: the seed is the owner's own target; while a build of theirs holds
/// Cargo's lock on it Kronn builds nothing in it, says so in the record, and the
/// lane falls back to what it did before (a seed being written is not cloned).
#[test]
fn a_seed_the_owner_is_building_is_left_alone_and_the_fallback_is_reported() {
    let fx = fixture();
    let target = fx.main_crate("redis-flush", LOCK_CC);
    let seed_build = ScriptedBuild::ok();
    let host = aligned_host(&seed_build);

    let owner_build = std::fs::File::open(target.join(DEBUG_DIR).join(CARGO_BUILD_LOCK)).unwrap();
    FileExt::try_lock_exclusive(&owner_build).unwrap();
    let lane = fx.crate_lane("kt-1742-held", &[("redis-flush", LOCK_CC)]);
    let started = Instant::now();
    let record = warm_with(&lane, &host, &ScriptedBuild::ok(), &RecordingClone::new());

    assert!(
        started.elapsed() < Duration::from_secs(120),
        "the wait for the lock is bounded"
    );
    let SeedAlignment::NotAligned { reason } = &record.crates[0].seed_aligned else {
        panic!("expected a reported fallback, got {record:?}");
    };
    assert!(reason.contains("holds the seed's Cargo lock"), "{reason}");
    assert!(
        seed_build.calls().is_empty(),
        "nothing built in their target"
    );
    assert!(
        matches!(record.seed, SeedOutcome::NoSource { .. }),
        "a seed a build is writing is not cloned: {record:?}"
    );
    assert!(!lane.cargo_target_dir.join(DEBUG_DIR).exists());

    // Their build over, the next lane aligns and clones.
    FileExt::unlock(&owner_build).unwrap();
    let next = fx.crate_lane("kt-1742-free", &[("redis-flush", LOCK_CC)]);
    let record = warm_with(&next, &host, &ScriptedBuild::ok(), &RecordingClone::new());
    assert!(
        matches!(
            record.crates[0].seed_aligned,
            SeedAlignment::Aligned { rebuilt: true, .. }
        ),
        "{record:?}"
    );
    assert!(matches!(record.seed, SeedOutcome::Cloned { .. }));
}

/// KT-1742: a failed seed build is reported and never blocks the lane.
#[test]
fn a_failed_seed_build_is_reported_and_the_seed_is_cloned_as_it_is() {
    let fx = fixture();
    fx.main_crate("redis-flush", LOCK_CC);
    let seed_build = ScriptedBuild::with(false, "error: linker `cc` not found");
    let host = aligned_host(&seed_build);
    let lane = fx.crate_lane("kt-1742-failed", &[("redis-flush", LOCK_CC)]);
    let record = warm_with(&lane, &host, &ScriptedBuild::ok(), &RecordingClone::new());

    let SeedAlignment::NotAligned { reason } = &record.crates[0].seed_aligned else {
        panic!("{record:?}");
    };
    assert!(reason.contains("linker `cc` not found"), "{reason}");
    assert!(
        matches!(record.seed, SeedOutcome::Cloned { .. }),
        "{record:?}"
    );
    assert!(
        !fx.repo
            .join("redis-flush")
            .join("target")
            .join(SEED_STAMP)
            .exists(),
        "no stamp for a build that did not finish"
    );
}

/// KT-1742: the warm-up does not assume Kronn's layout. Every Rust workspace
/// root found from the manifests is built, seeded from its own target and
/// aligned; the lane has one `debug/`, so the seeds are merged into it.
#[test]
fn every_rust_root_of_the_repository_is_warmed_seeded_and_aligned_wherever_it_is() {
    let fx = fixture();
    let redis = fx.main_crate("redis-flush", LOCK_CC);
    let exporter = fx.main_crate("tools/exporter", LOCK_B);
    std::fs::write(
        exporter
            .join(DEBUG_DIR)
            .join("deps")
            .join("libexporter.rlib"),
        "exporter",
    )
    .unwrap();
    let seed_build = ScriptedBuild::ok();
    let host = aligned_host(&seed_build);
    let runner = ScriptedBuild::ok();
    let lane = fx.crate_lane(
        "kt-1742-roots",
        &[("redis-flush", LOCK_CC), ("tools/exporter", LOCK_B)],
    );

    let record = warm_with(&lane, &host, &runner, &RecordingClone::new());

    let paths: Vec<&str> = record.crates.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(paths, ["redis-flush", "tools/exporter"], "{record:?}");
    assert_eq!(record.crates[0].seed_target.as_ref(), Some(&redis));
    assert_eq!(record.crates[1].seed_target.as_ref(), Some(&exporter));
    assert!(record
        .crates
        .iter()
        .all(|c| matches!(c.seed_aligned, SeedAlignment::Aligned { rebuilt: true, .. })));
    let builds = runner.calls();
    assert_eq!(builds.len(), 2, "one build per root");
    assert_eq!(builds[0].cwd, lane.worktree.join("redis-flush"));
    assert_eq!(builds[1].cwd, lane.worktree.join("tools/exporter"));
    assert_eq!(seed_build.calls().len(), 2, "one seed build per root");
    assert!(matches!(record.first_build, FirstBuild::Succeeded { .. }));
    let deps = lane.cargo_target_dir.join(DEBUG_DIR).join("deps");
    assert!(deps.join("libdep.rlib").is_file(), "the first seed's units");
    assert!(
        deps.join("libexporter.rlib").is_file(),
        "the second workspace's units are merged into the lane"
    );
    let roots = project_toolchains::rust_roots(&lane.worktree);
    assert_eq!(
        read_marker(&lane.cargo_target_dir).map(|m| m.lock_hash),
        project_toolchains::combined_lock_hash(&roots),
        "the marker covers every root's lock"
    );
}

/// KT-1742: where a crate builds is asked of Cargo, in the main checkout; when
/// it cannot say, the lane has no seed and the record names the crate.
#[test]
fn a_crate_whose_target_cannot_be_resolved_has_no_seed_and_the_record_says_which() {
    fn unresolved(_: &Path) -> Result<CargoMetadata, String> {
        Err("cargo metadata failed (exit status: 101)".into())
    }
    let fx = fixture();
    fx.main_crate("redis-flush", LOCK_CC);
    let seed_build = ScriptedBuild::ok();
    let mut host = aligned_host(&seed_build);
    host.metadata = &unresolved;
    let lane = fx.crate_lane("kt-1742-unresolved", &[("redis-flush", LOCK_CC)]);
    let record = warm_with(&lane, &host, &ScriptedBuild::ok(), &RecordingClone::new());

    let SeedOutcome::NoSource { reason } = &record.seed else {
        panic!("{record:?}");
    };
    assert!(
        reason.contains("no seed target could be resolved"),
        "{reason}"
    );
    assert!(reason.contains("redis-flush"), "{reason}");
    assert!(seed_build.calls().is_empty());
    assert!(matches!(
        record.crates[0].seed_aligned,
        SeedAlignment::Skipped { .. }
    ));
}

#[test]
fn seed_alignment_can_be_turned_off_and_has_nothing_to_align_without_a_compiler_environment() {
    let fx = fixture();
    fx.main_crate("redis-flush", LOCK_CC);
    let seed_build = ScriptedBuild::ok();

    let mut off = aligned_host(&seed_build);
    off.seed_alignment = false;
    let lane = fx.crate_lane("kt-1742-off", &[("redis-flush", LOCK_CC)]);
    let record = warm_with(&lane, &off, &ScriptedBuild::ok(), &RecordingClone::new());
    let SeedAlignment::Skipped { reason } = &record.crates[0].seed_aligned else {
        panic!("{record:?}");
    };
    assert!(reason.contains("off for this project"), "{reason}");
    assert!(matches!(record.seed, SeedOutcome::Cloned { .. }));

    let mut bare = aligned_host(&seed_build);
    bare.compiler_env = Vec::new();
    let lane = fx.crate_lane("kt-1742-bare", &[("redis-flush", LOCK_CC)]);
    let record = warm_with(&lane, &bare, &ScriptedBuild::ok(), &RecordingClone::new());
    let SeedAlignment::Skipped { reason } = &record.crates[0].seed_aligned else {
        panic!("{record:?}");
    };
    assert!(reason.contains("no compiler environment"), "{reason}");
    assert!(
        seed_build.calls().is_empty(),
        "nothing was ever built in the seed"
    );
}

/// KT-1742: a project with no Cargo workspace gets no cargo stub and no Cargo
/// warm-up, and the record says why.
#[test]
fn a_project_with_no_cargo_workspace_is_not_warmed_and_the_record_says_why() {
    fn no_cargo(_: &Path) -> Result<CargoMetadata, String> {
        panic!("cargo must not be asked about a project that has no Cargo workspace");
    }
    let fx = fixture();
    let lane = fx.plain_lane("kt-1742-js");
    let runner = ScriptedBuild::ok();
    let seed_build = ScriptedBuild::ok();
    let mut host = aligned_host(&seed_build);
    host.metadata = &no_cargo;
    let record = warm_with(&lane, &host, &runner, &RecordingClone::new());

    let FirstBuild::Skipped { reason } = &record.first_build else {
        panic!("{record:?}");
    };
    assert!(reason.contains("nothing to warm"), "{reason}");
    assert!(matches!(record.seed, SeedOutcome::NotApplicable { .. }));
    assert!(runner.calls().is_empty(), "no cargo");
    assert!(seed_build.calls().is_empty());
    assert!(!first_build_pending(&lane.worktree, &[]));
}

/// KT-1742: the owner declares the warm-up of a project that is not a Cargo one
/// (a composer or npm install): same bound, same record, same marker.
#[test]
fn a_declared_first_build_command_warms_a_project_that_is_not_a_cargo_one() {
    let fx = fixture();
    let lane = fx.plain_lane("kt-1742-composer");
    let runner = ScriptedBuild::ok().sandboxed();
    let seed_build = ScriptedBuild::ok();
    let mut host = aligned_host(&seed_build);
    host.first_build_command = Some("composer install --no-interaction".into());
    let record = warm_with(&lane, &host, &runner, &RecordingClone::new());

    let calls = runner.calls();
    assert_eq!(calls.len(), 1);
    let (program, shell_flag) = if cfg!(windows) {
        ("cmd", "/C")
    } else {
        ("sh", "-c")
    };
    assert_eq!(calls[0].program, program);
    assert_eq!(
        calls[0].args,
        [shell_flag, "composer install --no-interaction"]
    );
    assert_eq!(calls[0].cwd, lane.worktree, "run in the worktree root");
    // The same bound as a cargo warm-up (what is left of it, a moment later).
    assert!(calls[0].timeout <= settings().first_build_timeout);
    assert!(calls[0].timeout > settings().first_build_timeout - Duration::from_secs(30));
    assert_eq!(
        calls[0].priority,
        crate::core::background_priority::Priority::Background
    );
    assert!(matches!(record.first_build, FirstBuild::Succeeded { .. }));
    assert_eq!(record.crates.len(), 1);
    assert_eq!(record.crates[0].path, "command");
    assert!(matches!(record.seed, SeedOutcome::NotApplicable { .. }));
    assert!(read_marker(&lane.cargo_target_dir).is_some(), "marked warm");
    assert!(seed_build.calls().is_empty(), "a command builds no seed");

    // Warm for this command: a relaunch builds nothing; another command re-warms.
    let again = warm_with(&lane, &host, &runner, &RecordingClone::new());
    assert!(matches!(again.first_build, FirstBuild::Skipped { .. }));
    assert_eq!(runner.calls().len(), 1);
    host.first_build_command = Some("npm ci".into());
    let changed = warm_with(&lane, &host, &runner, &RecordingClone::new());
    assert!(matches!(changed.first_build, FirstBuild::Succeeded { .. }));
    assert_eq!(runner.calls().len(), 2);
}

/// KT-1742: the record's shape the journal and the UI read: `seed.aligned` and
/// each crate's own alignment, as tagged JSON.
#[test]
fn the_alignment_is_journalled_as_tagged_json() {
    let fx = fixture();
    fx.main_crate("redis-flush", LOCK_CC);
    let seed_build = ScriptedBuild::ok();
    let host = aligned_host(&seed_build);
    let lane = fx.crate_lane("kt-1742-json", &[("redis-flush", LOCK_CC)]);
    let record = warm_with(&lane, &host, &ScriptedBuild::ok(), &RecordingClone::new());

    let json = serde_json::to_value(&record).unwrap();
    assert_eq!(json["seed"]["aligned"]["state"], "aligned");
    assert_eq!(json["seed"]["aligned"]["rebuilt"], true);
    assert_eq!(json["crates"][0]["path"], "redis-flush");
    assert_eq!(json["crates"][0]["seed_aligned"]["state"], "aligned");
    assert_eq!(
        serde_json::from_value::<WarmStartRecord>(json).unwrap(),
        record
    );
    let skipped = serde_json::to_value(SeedAlignment::skipped("why")).unwrap();
    assert_eq!(skipped["state"], "skipped");
    assert_eq!(skipped["reason"], "why");
    let refused = serde_json::to_value(SeedAlignment::NotAligned {
        reason: "held".into(),
    })
    .unwrap();
    assert_eq!(refused["state"], "not_aligned");
}

#[path = "task_worker_lane_warm_roots_test.rs"]
mod roots;

#[path = "task_worker_lane_warm_seed_wait_test.rs"]
mod seed_wait;

// ── KT-1727: the integration seed ────────────────────────────────────────

fn git_in(dir: &Path, args: &[&str]) -> String {
    let output = crate::core::cmd::git_cmd()
        .args([
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(crate::core::cmd::hostile_git::fixture_args(args))
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

/// The fixture's repository as a Git repository on `integ`: a `backend` root
/// the validations build and a `desktop` root none does.
fn integration_repo(fx: &Fixture) {
    for (file, text) in [
        ("backend/Cargo.toml", "[package]\nname = \"b\"\n"),
        ("backend/Cargo.lock", LOCK_A),
        ("backend/src/lib.rs", "pub fn b() {}\n"),
        ("desktop/Cargo.toml", "[package]\nname = \"d\"\n"),
        ("desktop/Cargo.lock", LOCK_B),
        (".gitignore", "/target/\n/.kronn/\n"),
    ] {
        let path = fx.repo.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    git_in(&fx.repo, &["init", "-q", "-b", "integ"]);
    git_in(&fx.repo, &["add", "-A"]);
    git_in(&fx.repo, &["commit", "-qm", "base"]);
}

fn integration_lane(fx: &Fixture, name: &str, at: &str) -> WorkerLane {
    let worktree = fx
        .repo
        .join(".kronn/worktrees")
        .join(format!("task-{name}"));
    git_in(
        &fx.repo,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            worktree.to_str().unwrap(),
            at,
        ],
    );
    WorkerLane::for_worktree(&worktree).unwrap()
}

/// Builds a seed as Cargo would leave it: a dependency unit and a workspace
/// unit that names the checkout it was built in.
struct SeedCargo {
    calls: Mutex<Vec<ProbeCommand>>,
}

impl SeedCargo {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
        })
    }

    /// The seed's builds, by their cargo arguments (they run confined).
    fn builds(&self) -> Vec<(Vec<String>, PathBuf)> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|call| {
                let at = call.args.iter().position(|arg| arg == "cargo")?;
                let args = call.args[at + 1..].to_vec();
                (args[0] != "fetch").then(|| (args, call.cwd.clone()))
            })
            .collect()
    }
}

impl ProbeRunner for SeedCargo {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        self.calls.lock().unwrap().push(probe.clone());
        let target = probe
            .env
            .iter()
            .find(|(name, _)| name == "CARGO_TARGET_DIR")
            .map(|(_, value)| PathBuf::from(value))
            .unwrap();
        let fingerprints = target.join("debug/.fingerprint");
        std::fs::create_dir_all(fingerprints.join("dep-1111aaaa")).unwrap();
        std::fs::write(
            fingerprints.join("dep-1111aaaa/dep-lib-dep"),
            "/registry/dep/src/lib.rs",
        )
        .unwrap();
        std::fs::create_dir_all(fingerprints.join("b-2222bbbb")).unwrap();
        std::fs::write(
            fingerprints.join("b-2222bbbb/dep-lib-b"),
            probe
                .cwd
                .join("backend/../shared.txt")
                .to_string_lossy()
                .as_bytes(),
        )
        .unwrap();
        std::fs::write(target.join("debug").join(CARGO_BUILD_LOCK), "").unwrap();
        ProbeOutcome {
            success: true,
            detail: String::new(),
        }
    }
}

fn integration_plan() -> WarmPlan {
    WarmPlan {
        builds: vec![task_worker_warm_plan::PlannedBuild {
            root: "backend".into(),
            args: [
                "test",
                "--manifest-path",
                "backend/Cargo.toml",
                "--lib",
                "--no-run",
                "--locked",
                "--offline",
            ]
            .map(String::from)
            .to_vec(),
        }],
        default_roots: Vec::new(),
        notes: Vec::new(),
    }
}

fn warm_from_integration(
    fx: &Fixture,
    lane: &WorkerLane,
    seed_cargo: &Arc<SeedCargo>,
    runner: &ScriptedBuild,
) -> WarmStartRecord {
    let clone = RecordingClone::new();
    warm_from_integration_cloning(fx, lane, seed_cargo, runner, &|source, destination| {
        clone.call(source, destination)
    })
}

fn warm_from_integration_cloning(
    fx: &Fixture,
    lane: &WorkerLane,
    seed_cargo: &Arc<SeedCargo>,
    runner: &ScriptedBuild,
    clone: CloneTree<'_>,
) -> WarmStartRecord {
    let seed_runner = SeedRunner {
        mechanism: Arc::new(|| Ok(crate::core::task_worker_sandbox::Mechanism::Seatbelt)),
        inner: seed_cargo.clone(),
    };
    let host = WarmHost {
        plan: Some(integration_plan()),
        integration_seed: Some(IntegrationSeedHost {
            repo: fx.repo.clone(),
            branch: "integ".into(),
            runner: &seed_runner,
            fetch: None,
        }),
        ..host()
    };
    warm_lane(
        lane,
        &provisioned(),
        &settings(),
        &host,
        &BuildGate::new(),
        runner,
        clone,
        |_| {},
    )
}

#[test]
fn a_lane_at_the_integration_tip_clones_the_seed_kronn_built_there() {
    let fx = fixture();
    integration_repo(&fx);
    let lane = integration_lane(&fx, "kt-1", "integ");
    let seed_cargo = SeedCargo::new();
    let runner = ScriptedBuild::ok();

    let record = warm_from_integration(&fx, &lane, &seed_cargo, &runner);

    let layout = integration_seed::SeedLayout::of(&fx.repo, "integ");
    let SeedOutcome::Cloned { source, kind, .. } = &record.seed else {
        panic!("expected a clone, got {record:?}");
    };
    assert_eq!(
        (source, *kind),
        (&layout.target, SeedSourceKind::IntegrationSeed)
    );
    let used = record.integration_seed.as_ref().unwrap();
    assert!(used.used, "{used:?}");
    assert!(matches!(
        used.refresh,
        Some(SeedRefresh::Built { rebuilt: true, .. })
    ));
    // The seed was built in Kronn's checkout with the lane's command; the main
    // checkout was not aligned.
    let seed_build = seed_cargo.builds();
    assert_eq!(seed_build.len(), 1);
    assert_eq!(seed_build[0].0, integration_plan().builds[0].args);
    assert_eq!(seed_build[0].1, layout.checkout);
    // The unit naming the seed checkout was dropped; the dependency kept.
    let portability = record.seed_portability.as_ref().unwrap();
    assert_eq!(portability.dropped_sample, ["b-2222bbbb"]);
    assert!(
        portability.mtimes_aligned.is_some_and(|n| n >= 3),
        "{portability:?}"
    );
    let lane_fingerprints = lane.cargo_target_dir.join("debug/.fingerprint");
    assert!(lane_fingerprints.join("dep-1111aaaa").exists());
    assert!(!lane_fingerprints.join("b-2222bbbb").exists());
    // The lane's first build is the planned one, from the worktree root; the
    // desktop root no validation builds is not built.
    let calls = runner.calls();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0].args, integration_plan().builds[0].args);
    assert_eq!(calls[0].cwd, lane.worktree);
    assert_eq!(
        record
            .crates
            .iter()
            .map(|c| c.path.as_str())
            .collect::<Vec<_>>(),
        ["backend"]
    );

    // A second lane at the same tip clones the seed as it is.
    let second = integration_lane(&fx, "kt-2", "integ");
    let seed_again = SeedCargo::new();
    let record = warm_from_integration(&fx, &second, &seed_again, &ScriptedBuild::ok());
    assert!(
        seed_again.calls.lock().unwrap().is_empty(),
        "no rebuild of the seed"
    );
    let used = record.integration_seed.unwrap();
    assert!(used.used && used.refresh.is_none(), "{used:?}");
}

/// KT-2244 — what a build script like utoipa-swagger-ui's leaves in `debug/`,
/// built in `target`: an `embed.rs` naming a file of its `OUT_DIR`, and the
/// library's dep-info naming that `embed.rs`.
fn plant_embedding_unit(debug: &Path, target: &Path, unit: &str) -> PathBuf {
    let embed = debug.join(format!("build/{unit}/out/embed.rs"));
    std::fs::create_dir_all(embed.parent().unwrap()).unwrap();
    std::fs::write(&embed, embed_naming(target, unit)).unwrap();
    std::fs::create_dir_all(debug.join("deps")).unwrap();
    std::fs::write(
        debug.join(format!("deps/{unit}.d")),
        format!(
            "{0}/debug/deps/lib{unit}.rmeta: {0}/debug/build/{unit}/out/embed.rs\n",
            target.display()
        ),
    )
    .unwrap();
    embed
}

fn embed_naming(target: &Path, unit: &str) -> String {
    format!(
        "pub const A: &[u8] = include_bytes!(\"{}/debug/build/{unit}/out/dist/a.js\");\n",
        target.display()
    )
}

/// KT-2244 — a seed kept before its outputs were relocated names the build
/// directory it was built in, pruned since: the lane's warm-up finds it in its
/// clone, makes it name the lane's own target, and its steps say so.
#[cfg(unix)] // open_lane_debug requires a POSIX lane write root for relocation (KT-2244)
#[test]
fn a_lane_warm_up_relocates_cloned_outputs_naming_a_pruned_seed_build_directory() {
    let fx = fixture();
    integration_repo(&fx);
    let first = integration_lane(&fx, "kt-2244-a", "integ");
    warm_from_integration(&fx, &first, &SeedCargo::new(), &ScriptedBuild::ok());
    let layout = integration_seed::SeedLayout::of(&fx.repo, "integ");
    let gone = layout
        .root
        .join("build-61998-1796482439529253000-34/target");
    let seed_debug = layout.target.join("debug");
    let seed_embed = plant_embedding_unit(&seed_debug, &layout.target, "ui-1111");
    std::fs::write(&seed_embed, embed_naming(&gone, "ui-1111")).unwrap();
    let lane = integration_lane(&fx, "kt-2244-b", "integ");

    let record = warm_from_integration(&fx, &lane, &SeedCargo::new(), &ScriptedBuild::ok());

    assert!(
        matches!(
            record.seed,
            SeedOutcome::Cloned {
                kind: SeedSourceKind::IntegrationSeed,
                ..
            }
        ),
        "{record:?}"
    );
    let relocated = record
        .relocation
        .clone()
        .unwrap_or_else(|| panic!("the warm-up record says nothing of a relocation: {record:?}"));
    // The dep-info named the seed's target, the `embed.rs` its build directory.
    assert_eq!(relocated.files, 2, "{relocated:?}");
    let mut from = vec![
        gone.display().to_string(),
        layout.target.display().to_string(),
    ];
    from.sort();
    assert_eq!(relocated.from, from);
    assert_eq!(relocated.dropped, 0);
    let lane_embed = lane
        .cargo_target_dir
        .join("debug/build/ui-1111/out/embed.rs");
    assert_eq!(
        std::fs::read_to_string(lane_embed).unwrap(),
        embed_naming(&lane.cargo_target_dir, "ui-1111")
    );
    // The seed itself is not the lane's to write.
    assert_eq!(
        std::fs::read_to_string(&seed_embed).unwrap(),
        embed_naming(&gone, "ui-1111")
    );
    // Said in the warm-up's steps, beside the clone.
    let steps = record.timed_steps();
    assert!(
        steps
            .iter()
            .any(|(step, _)| *step == WarmingStepKind::OutputRelocation),
        "{steps:?}"
    );
}

/// KT-2244 — a lane cloned before the fix keeps a `debug/` naming a seed build
/// directory a refresh then removed (with the link made by hand at its path):
/// its next warm-up finds it already there, relocates what names a unit it
/// holds, makes the unit naming one it lacks build again, before the worker
/// starts, and its steps say so.
#[cfg(unix)] // open_lane_debug requires a POSIX lane write root for relocation (KT-2244)
#[test]
fn an_already_present_lane_target_naming_a_removed_seed_build_directory_is_repaired_at_warm_up() {
    let fx = fixture();
    integration_repo(&fx);
    let lane = integration_lane(&fx, "kt-2244-d", "integ");
    warm_from_integration(&fx, &lane, &SeedCargo::new(), &ScriptedBuild::ok());
    let layout = integration_seed::SeedLayout::of(&fx.repo, "integ");
    let gone = layout.root.join("build-61998-1796365703046462000-6/target");
    let debug = lane.cargo_target_dir.join("debug");
    // As a clone of a seed kept before the fix left it.
    let embed = plant_embedding_unit(&debug, &gone, "utoipa-swagger-ui-eef5");
    // A unit naming a unit directory of the seed build that this lane lacks.
    std::fs::create_dir_all(debug.join("build/aws-lc-sys-1a2b")).unwrap();
    std::fs::write(
        debug.join("build/aws-lc-sys-1a2b/output"),
        format!(
            "cargo:rustc-link-search=native={}/debug/build/aws-lc-sys-9f9f/out\n",
            gone.display()
        ),
    )
    .unwrap();
    std::fs::create_dir_all(debug.join(".fingerprint/aws-lc-sys-1a2b")).unwrap();
    assert!(!gone.exists());

    let record = warm_from_integration(&fx, &lane, &SeedCargo::new(), &ScriptedBuild::ok());

    assert!(
        matches!(record.seed, SeedOutcome::AlreadyPresent),
        "{record:?}"
    );
    let relocated = record
        .relocation
        .clone()
        .unwrap_or_else(|| panic!("the warm-up record says nothing of a relocation: {record:?}"));
    // The `embed.rs` and its dep-info; the `output` naming what is gone drops
    // its unit instead.
    assert_eq!(relocated.files, 2, "{relocated:?}");
    assert_eq!(relocated.from, std::slice::from_ref(&gone));
    assert_eq!(relocated.dropped_sample, ["aws-lc-sys-1a2b"]);
    assert_eq!(
        std::fs::read_to_string(&embed).unwrap(),
        embed_naming(&lane.cargo_target_dir, "utoipa-swagger-ui-eef5")
    );
    assert!(
        !debug.join(".fingerprint/aws-lc-sys-1a2b").exists(),
        "the unit naming a unit directory it lacks builds again"
    );
    // The rest of the lane's target is its own still: the seed's units stay.
    assert!(debug.join(".fingerprint/dep-1111aaaa").exists());
    let steps = record.timed_steps();
    assert!(
        steps
            .iter()
            .any(|(step, _)| *step == WarmingStepKind::OutputRelocation),
        "{steps:?}"
    );
    assert_eq!(
        record.relocation_status,
        Some(WarmingRelocationStatus::Relocated)
    );

    // Once: the next warm-up surveys it and finds nothing.
    let again = warm_from_integration(&fx, &lane, &SeedCargo::new(), &ScriptedBuild::ok());
    let surveyed = again.relocation.clone().unwrap();
    assert!(surveyed.is_empty(), "{surveyed:?}");
    assert_eq!(
        again.relocation_status,
        Some(WarmingRelocationStatus::NothingToDo)
    );
}

/// A warmed integration lane whose `debug/` then names `gone`, a seed build
/// directory, as a clone of a seed kept before the fix does.
fn lane_naming_a_seed_build_directory(fx: &Fixture, name: &str) -> (WorkerLane, PathBuf, PathBuf) {
    integration_repo(fx);
    let lane = integration_lane(fx, name, "integ");
    warm_from_integration(fx, &lane, &SeedCargo::new(), &ScriptedBuild::ok());
    let layout = integration_seed::SeedLayout::of(&fx.repo, "integ");
    let gone = layout
        .root
        .join("build-61998-1796482439529253000-34/target");
    let embed = plant_embedding_unit(
        &lane.cargo_target_dir.join("debug"),
        &gone,
        "utoipa-swagger-ui-eef5",
    );
    (lane, gone, embed)
}

fn note_of(repair: &PresentRepair) -> String {
    repair.report().note.clone().unwrap_or_default()
}

/// KT-2244 — a build that holds the lane target's Cargo lock is not waited
/// for nor raced: the lane is not checked, and the report says why.
#[cfg(unix)] // open_lane_debug requires a POSIX lane write root for relocation (KT-2244)
#[test]
fn a_lane_warm_up_whose_cargo_lock_is_held_does_not_check_the_lane() {
    let fx = fixture();
    let (lane, gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-l");
    for name in [CARGO_BUILD_LOCK, ".cargo-build-lock"] {
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lane.cargo_target_dir.join("debug").join(name))
            .unwrap();
        FileExt::lock_exclusive(&lock).unwrap();

        let repair = relocate_present(&lane, &CancellationToken::new());

        FileExt::unlock(&lock).unwrap();
        assert!(
            matches!(&repair, PresentRepair::NotChecked(report)
                if report.reason == Some(WarmingRelocationReason::BuildRunning)),
            "{name}: {repair:?}"
        );
        assert_eq!(repair.status(), WarmingRelocationStatus::NotChecked);
        assert!(note_of(&repair).contains("a build holds"), "{repair:?}");
        assert_eq!(
            std::fs::read_to_string(&embed).unwrap(),
            embed_naming(&gone, "utoipa-swagger-ui-eef5")
        );
    }
}

/// KT-2244 — outputs that cannot be read are no proof of anything: the warm
/// lane is kept, never removed, and the report says so.
#[cfg(unix)] // permissions through std::os::unix
#[test]
fn a_lane_warm_up_whose_outputs_cannot_be_read_keeps_the_lane() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture();
    let (lane, _gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-e");
    let deps = lane.cargo_target_dir.join("debug/deps");
    std::fs::set_permissions(&deps, std::fs::Permissions::from_mode(0o000)).unwrap();

    let repair = relocate_present(&lane, &CancellationToken::new());

    std::fs::set_permissions(&deps, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        matches!(&repair, PresentRepair::NotChecked(report)
            if report.reason == Some(WarmingRelocationReason::Unreadable)),
        "{repair:?}"
    );
    assert!(note_of(&repair).contains("cannot be read"), "{repair:?}");
    assert!(embed.exists(), "the lane's debug/ is kept");
}

/// KT-2244 (round 5, B-2) — a lane outside the managed layout keeps its target
/// in its worktree, which the worker may have swapped for a link to another
/// lane: it is never checked, so nothing is locked, rewritten or removed there.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_lane_warm_up_outside_the_managed_layout_never_touches_what_its_target_leads_to() {
    let fx = fixture();
    let (other, gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-o");
    let worktree = fx.repo.join("loose/task-kt-2244-u");
    std::fs::create_dir_all(worktree.join(".kronn")).unwrap();
    std::os::unix::fs::symlink(&other.cargo_target_dir, worktree.join(".kronn/target")).unwrap();
    let unmanaged = WorkerLane::for_worktree(&worktree).unwrap();
    assert_eq!(unmanaged.main_checkout, None);

    let repair = relocate_present(&unmanaged, &CancellationToken::new());

    assert!(
        matches!(&repair, PresentRepair::NotChecked(report)
            if report.reason == Some(WarmingRelocationReason::OutsideLayout)),
        "{repair:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&embed).unwrap(),
        embed_naming(&gone, "utoipa-swagger-ui-eef5")
    );
    assert!(usable_marker(&other, false).is_some());
}

/// KT-2244 (round 5, B-1) — a lane whose `debug/` is a link: Kronn opens it
/// relative to the lane target without following it, so it locks, reads and
/// writes nothing in the directory it leads to.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_lane_warm_up_never_locks_nor_writes_through_a_linked_debug() {
    let fx = fixture();
    let (lane, gone, _embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-y");
    let outside = tempfile::tempdir().unwrap();
    let elsewhere = outside.path().join("debug");
    std::fs::rename(lane.cargo_target_dir.join("debug"), &elsewhere).unwrap();
    std::fs::remove_file(elsewhere.join(CARGO_BUILD_LOCK)).ok();
    std::os::unix::fs::symlink(&elsewhere, lane.cargo_target_dir.join("debug")).unwrap();

    let repair = relocate_present(&lane, &CancellationToken::new());

    assert!(
        matches!(&repair, PresentRepair::NotChecked(report)
            if report.reason == Some(WarmingRelocationReason::OutsideLayout)),
        "{repair:?}"
    );
    for name in seed_prune::CARGO_LOCKS {
        assert!(
            !elsewhere.join(name).exists(),
            "{name} made through the link"
        );
    }
    assert_eq!(
        std::fs::read_to_string(elsewhere.join("build/utoipa-swagger-ui-eef5/out/embed.rs"))
            .unwrap(),
        embed_naming(&gone, "utoipa-swagger-ui-eef5")
    );
}

/// KT-2244 (round 5, C-5) — the lane's `debug/` is relocated in place, under
/// every one of its own Cargo locks: the very files a waiting Cargo locked,
/// no swapped-in copy. Its inode is the same before and after, and nothing is
/// staged beside the lane.
#[cfg(unix)] // compares inodes through std::os::unix
#[test]
fn a_lane_warm_up_relocates_in_place_under_every_cargo_lock() {
    use std::os::unix::fs::MetadataExt;
    let fx = fixture();
    let (lane, _gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-k");
    let debug = lane.cargo_target_dir.join("debug");
    std::fs::write(debug.join(".cargo-artifact-lock"), "").unwrap();
    let inode = std::fs::metadata(&debug).unwrap().ino();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let probe = Arc::clone(&seen);
    let probe_debug = debug.clone();
    integration_seed::test_hook::set("lane-relocation-locked", move || {
        for name in seed_prune::CARGO_LOCKS {
            let lock = std::fs::File::open(probe_debug.join(name)).unwrap();
            probe
                .lock()
                .unwrap()
                .push((name, FileExt::try_lock_exclusive(&lock).is_err()));
        }
    });

    let repair = relocate_present(&lane, &CancellationToken::new());
    integration_seed::test_hook::clear();

    assert!(matches!(repair, PresentRepair::Repaired(_)), "{repair:?}");
    assert_eq!(
        *seen.lock().unwrap(),
        seed_prune::CARGO_LOCKS.map(|name| (name, true)),
        "a build could take the lane while the repair ran"
    );
    assert_eq!(std::fs::metadata(&debug).unwrap().ino(), inode);
    assert_eq!(
        std::fs::read_to_string(&embed).unwrap(),
        embed_naming(&lane.cargo_target_dir, "utoipa-swagger-ui-eef5")
    );
    assert!(!debug.join(relocation::STAGING_DIR).exists());
    for name in seed_prune::CARGO_LOCKS {
        let lock = std::fs::File::open(debug.join(name)).unwrap();
        assert!(
            FileExt::try_lock_exclusive(&lock).is_ok(),
            "{name} is still held"
        );
    }
    let staged = std::fs::read_dir(fx.repo.join("target/.kronn-seeding"))
        .map(|entries| entries.flatten().count())
        .unwrap_or(0);
    assert_eq!(staged, 0);
}

/// KT-2244 — a lane whose relocation fails loses its `debug/` (removed
/// through the lane target's fd), and the same warm-up seeds it again from
/// the integration seed rather than leaving it cold; the record keeps why,
/// without claiming a seeding the card shows on its own.
#[cfg(unix)] // permissions through std::os::unix
#[test]
fn a_lane_warm_up_whose_relocation_fails_removes_the_debug_and_seeds_it_again() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture();
    let (lane, _gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-f");
    let lane_debug = lane.cargo_target_dir.join("debug");
    // Surveyed fine; then its dep-info cannot be read any more: the
    // relocation fails on a file of no unit.
    let dep_info = lane_debug.join("deps/utoipa-swagger-ui-eef5.d");
    integration_seed::test_hook::set("lane-relocation-locked", move || {
        std::fs::set_permissions(&dep_info, std::fs::Permissions::from_mode(0o000)).unwrap();
    });

    let record = warm_from_integration(&fx, &lane, &SeedCargo::new(), &ScriptedBuild::ok());
    integration_seed::test_hook::clear();

    assert!(
        matches!(
            record.seed,
            SeedOutcome::Cloned {
                kind: SeedSourceKind::IntegrationSeed,
                ..
            }
        ),
        "{record:?}"
    );
    let relocation = record.relocation.clone().unwrap();
    let note = relocation.note.as_deref().unwrap_or("");
    assert!(
        note.contains("cannot be relocated") && note.contains("removed"),
        "{note}"
    );
    assert!(!note.contains("seeded again"), "{note}");
    assert_eq!(
        relocation.reason,
        Some(WarmingRelocationReason::RelocationFailed)
    );
    // The planted unit was the lane's, not the seed's: gone with its debug/.
    assert!(!embed.exists());
    assert!(lane_debug.join(".fingerprint/dep-1111aaaa").exists());
}

/// KT-2244 — a `debug/` that fails to relocate and cannot be moved aside
/// either loses its warm marker: the lane's first build runs again, and the
/// check says the outputs were kept, not removed. An immutable `debug/`
/// (`chflags uchg`, macOS) can be neither written in nor renamed.
#[cfg(target_os = "macos")] // locks the folder with chflags uchg, which only macOS has
#[test]
fn a_lane_warm_up_that_cannot_remove_a_failed_debug_drops_its_warm_marker() {
    let fx = fixture();
    let (lane, _gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-i");
    assert!(usable_marker(&lane, false).is_some());
    let debug = lane.cargo_target_dir.join("debug");
    let chflags = |flag: &str, path: &Path| {
        std::process::Command::new("chflags")
            .arg(flag)
            .arg(path)
            .status()
            .is_ok_and(|status| status.success())
    };
    let sealed = debug.clone();
    integration_seed::test_hook::set("lane-relocation-locked", move || {
        assert!(std::process::Command::new("chflags")
            .arg("uchg")
            .arg(&sealed)
            .status()
            .is_ok_and(|status| status.success()));
    });

    let repair = relocate_present(&lane, &CancellationToken::new());
    integration_seed::test_hook::clear();
    assert!(chflags("nouchg", &debug));

    assert_eq!(
        repair.status(),
        WarmingRelocationStatus::Invalidated,
        "{repair:?}"
    );
    assert!(note_of(&repair).contains("warm marker"), "{repair:?}");
    assert!(lane.cargo_target_dir.join("debug").exists());
    assert!(usable_marker(&lane, false).is_none());
    let _ = embed;
}

/// KT-2244 — a warm-up cancelled after the survey, before the relocation,
/// leaves the lane alone, and says it checked it.
#[cfg(unix)] // open_lane_debug requires a POSIX lane write root for relocation (KT-2244)
#[test]
fn a_cancelled_lane_warm_up_leaves_a_lane_to_relocate_as_it_is() {
    let fx = fixture();
    let (lane, gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-c");
    let cancel = CancellationToken::new();
    let cancelling = cancel.clone();
    integration_seed::test_hook::set("lane-relocation-locked", move || cancelling.cancel());

    let repair = relocate_present(&lane, &cancel);
    integration_seed::test_hook::clear();

    assert!(matches!(repair, PresentRepair::LeftAsIs(_)), "{repair:?}");
    assert_eq!(repair.status(), WarmingRelocationStatus::LeftAsIs);
    assert_eq!(
        repair.report().reason,
        Some(WarmingRelocationReason::Cancelled)
    );
    assert_eq!(repair.report().files, 2, "the survey's count: {repair:?}");
    assert_eq!(
        std::fs::read_to_string(&embed).unwrap(),
        embed_naming(&gone, "utoipa-swagger-ui-eef5")
    );
}

/// KT-2244 (round 4, SF-2) — a warm-up given up on never touches the lane:
/// not even checked when given up on before, left as it is when given up on
/// after its survey (KT-2226: the worker may be building in it).
#[cfg(unix)] // open_lane_debug requires a POSIX lane write root for relocation (KT-2244)
#[test]
fn a_lane_warm_up_given_up_on_never_touches_the_lane() {
    let fx = fixture();
    let (lane, gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-g");
    let exec = format!("kt-2244-given-up-{}", std::process::id());
    let beacon = warm_beacon::open(&exec, WarmingStepKind::SeedClone, Duration::from_secs(60));
    let lease = warm_beacon::Lease::new(&exec, beacon.generation());
    let _bound = warm_beacon::bind_thread(&lease);
    let revoking = lease.clone();
    integration_seed::test_hook::set("lane-relocation-locked", move || {
        warm_beacon::revoke(&revoking);
    });
    // Given up on once surveyed: the hook revokes before the relocation.
    let surveyed = relocate_present(&lane, &CancellationToken::new());
    integration_seed::test_hook::clear();

    assert!(
        matches!(&surveyed, PresentRepair::LeftAsIs(report)
            if report.reason == Some(WarmingRelocationReason::GivenUp)),
        "{surveyed:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&embed).unwrap(),
        embed_naming(&gone, "utoipa-swagger-ui-eef5")
    );
    // Given up already when it starts: nothing is even locked or surveyed.
    let again = relocate_present(&lane, &CancellationToken::new());
    assert!(
        matches!(&again, PresentRepair::NotChecked(report)
            if report.reason == Some(WarmingRelocationReason::GivenUp)),
        "{again:?}"
    );
    assert!(embed.exists());
    // Nor is a seed staged for it.
    assert_eq!(private_staging(&lane), None);
}

/// KT-2244 (round 5, C-6) — a staging is swept only when the process that
/// named it is dead: one of this process (a warm-up given up on that still
/// runs beside the next) or of a live one stays.
#[cfg(unix)] // a dead process is told by the POSIX signal 0 (libc::kill)
#[test]
fn a_lane_warm_up_sweeps_only_the_stagings_of_dead_processes() {
    let fx = fixture();
    integration_repo(&fx);
    let lane = integration_lane(&fx, "kt-2244-w", "integ");
    let seeding = fx.repo.join("target/.kronn-seeding");
    let mut child = std::process::Command::new("true").spawn().unwrap();
    let dead = child.id();
    child.wait().unwrap();
    let own = seeding.join(format!("{}~{}-9", lane.name, std::process::id()));
    let gone = seeding.join(format!("{}~{dead}-1", lane.name));
    let parent = seeding.join(format!("{}~1-1", lane.name));
    let foreign = seeding.join(format!("other~{dead}-1"));
    for dir in [&own, &gone, &parent, &foreign] {
        std::fs::create_dir_all(dir.join("debug")).unwrap();
    }

    let fresh = private_staging(&lane).unwrap();

    assert!(own.exists(), "this process's staging may be in use");
    assert!(parent.exists(), "a live process's staging may be in use");
    assert!(!gone.exists(), "a dead process's staging is swept");
    assert!(
        foreign.exists(),
        "another lane's staging is not this lane's"
    );
    assert!(!fresh.exists());
}

/// KT-2244 — what a check came to, for the card: the status of each outcome,
/// and a lane removed and not seeded again says so rather than counting the
/// files its survey found as relocated.
#[test]
fn a_lane_warm_up_check_s_status_says_what_it_came_to() {
    let found = RelocationReport {
        files: 449,
        ..Default::default()
    };
    assert_eq!(
        PresentRepair::Repaired(found.clone()).status(),
        WarmingRelocationStatus::Relocated
    );
    assert_eq!(
        PresentRepair::Repaired(RelocationReport::default()).status(),
        WarmingRelocationStatus::NothingToDo
    );
    assert_eq!(
        PresentRepair::NotChecked(RelocationReport::default()).status(),
        WarmingRelocationStatus::NotChecked
    );
    assert_eq!(
        PresentRepair::LeftAsIs(found.clone()).status(),
        WarmingRelocationStatus::LeftAsIs
    );
    assert_eq!(
        PresentRepair::Removed {
            report: found.clone(),
            removed: false
        }
        .status(),
        WarmingRelocationStatus::Invalidated
    );
    let removed = PresentRepair::Removed {
        report: RelocationReport {
            reason: Some(WarmingRelocationReason::RelocationFailed),
            note: Some("removed".into()),
            ..found.clone()
        },
        removed: true,
    };
    assert_eq!(removed.status(), WarmingRelocationStatus::Removed);
    let repaired = Some(removed);
    // Nothing seeded it again: removed, with the survey's count and why.
    let (report, status) = after_removal(None, &repaired).unwrap();
    assert_eq!(status, WarmingRelocationStatus::Removed);
    assert_eq!(report.note.as_deref(), Some("removed"));
    // Seeded again: what relocating the new clone did, still saying why.
    let clone = RelocationReport {
        files: 3,
        ..Default::default()
    };
    let (report, status) = after_removal(Some(clone), &repaired).unwrap();
    assert_eq!(status, WarmingRelocationStatus::Relocated);
    assert_eq!(report.files, 3);
    assert_eq!(report.note.as_deref(), Some("removed"));
    assert_eq!(
        report.reason,
        Some(WarmingRelocationReason::RelocationFailed)
    );
}

/// KT-2244 (round 5, E-9) — a `cp --reflink` that fails on a full disk says
/// so, and the relocation reads it as such: never as "no reflink".
#[cfg(unix)] // reads the errno of a POSIX cp failure (ENOSPC, EDQUOT)
#[test]
fn a_lane_warm_up_reads_a_full_disk_in_cp_s_failure() {
    let full = cp_failure("cp: error writing 'x/y': No space left on device\n");
    assert!(relocation::out_of_space(&full), "{full:?}");
    let quota = cp_failure("cp: cannot create 'x': Disk quota exceeded");
    assert!(relocation::out_of_space(&quota), "{quota:?}");
    let no_reflink = cp_failure("cp: failed to clone 'x': Operation not supported");
    assert!(!relocation::out_of_space(&no_reflink));
    assert_eq!(no_reflink.kind(), io::ErrorKind::Unsupported);
}

#[test]
fn a_lane_not_at_the_integration_tip_never_takes_or_rebuilds_the_seed() {
    let fx = fixture();
    integration_repo(&fx);
    let base = git_in(&fx.repo, &["rev-parse", "HEAD"]);
    std::fs::write(fx.repo.join("backend/src/lib.rs"), "pub fn b() { }\n").unwrap();
    git_in(&fx.repo, &["commit", "-qam", "tip moved"]);
    let lane = integration_lane(&fx, "kt-3", &base);
    let seed_cargo = SeedCargo::new();

    let record = warm_from_integration(&fx, &lane, &seed_cargo, &ScriptedBuild::ok());

    assert!(seed_cargo.calls.lock().unwrap().is_empty());
    let used = record.integration_seed.unwrap();
    assert!(!used.used);
    assert!(used.detail.contains("not at the tip"), "{}", used.detail);
    assert!(!matches!(
        record.seed,
        SeedOutcome::Cloned {
            kind: SeedSourceKind::IntegrationSeed,
            ..
        }
    ));
}

#[test]
fn a_main_checkout_seed_loses_the_units_that_name_the_main_checkout() {
    let fx = fixture();
    let lane = fx.lane("kt-4", LOCK_A);
    let target = fx.main_target();
    let fingerprints = target.join("debug/.fingerprint");
    std::fs::create_dir_all(fingerprints.join("kronn-9999aaaa")).unwrap();
    std::fs::write(
        fingerprints.join("kronn-9999aaaa/dep-lib-kronn"),
        fx.repo
            .join("backend/crates/host/../../src/host.rs")
            .to_string_lossy()
            .as_bytes(),
    )
    .unwrap();
    std::fs::create_dir_all(fingerprints.join("serde-1234abcd")).unwrap();
    std::fs::write(
        fingerprints.join("serde-1234abcd/dep-lib-serde"),
        target
            .join("debug/build/serde-1234abcd/out/x.rs")
            .to_string_lossy()
            .as_bytes(),
    )
    .unwrap();

    let record = warm(
        &lane,
        &ScriptedBuild::ok(),
        &RecordingClone::new(),
        &BuildGate::new(),
    );

    assert!(
        matches!(
            record.seed,
            SeedOutcome::Cloned {
                kind: SeedSourceKind::MainCheckout,
                ..
            }
        ),
        "{record:?}"
    );
    let lane_fingerprints = lane.cargo_target_dir.join("debug/.fingerprint");
    assert!(
        !lane_fingerprints.join("kronn-9999aaaa").exists(),
        "it would read the main checkout's sources"
    );
    assert!(
        lane_fingerprints.join("serde-1234abcd").exists(),
        "an OUT_DIR of the seed's own target is relocated"
    );
    assert_eq!(record.seed_portability.unwrap().dropped, 1);
}

/// KT-1727 measurement on a real repository, run by hand: refreshes the
/// integration seed of `KT1727_MEASURE_BRANCH` in the checkout
/// `KT1727_MEASURE_REPO`, seeds the lane worktree `KT1727_MEASURE_LANE` from it
/// with the real functions, and writes the lane's first build as a script beside
/// its target, so it runs once with the fingerprint log.
#[test]
#[ignore = "measurement on a real repository, run by hand"]
fn kt1727_measure_integration_seed() {
    let var = |name: &str| {
        crate::core::child_env::var_os(name)
            .and_then(|value| value.into_string().ok())
            .unwrap_or_else(|| panic!("{name} is not set"))
    };
    let repo = PathBuf::from(var("KT1727_MEASURE_REPO"));
    let branch = var("KT1727_MEASURE_BRANCH");
    let validations = vec![var("KT1727_MEASURE_VALIDATION")];
    let lane = WorkerLane::for_worktree(Path::new(&var("KT1727_MEASURE_LANE"))).unwrap();

    let started = Instant::now();
    let refresh = refresh_integration_seed(&repo, &branch, &validations, None);
    eprintln!(
        "KT1727 seed refresh after integration: {refresh:?} in {:?}",
        started.elapsed()
    );

    let effective =
        task_worker_lane_settings::effective_for(&lane.worktree, lane.main_checkout.as_deref());
    let plan = task_worker_warm_plan::derive(
        &validations,
        &lane.worktree,
        &project_toolchains::rust_roots(&lane.worktree),
    );
    let host = WarmHost {
        seed_alignment: false,
        compiler_env: effective.compiler_env,
        first_build_command: None,
        rust_roots: None,
        metadata: &project_toolchains::host_cargo_metadata,
        seed_runner: &ProcessProbeRunner,
        lock_wait: Duration::from_secs(5),
        plan,
        integration_seed: Some(IntegrationSeedHost {
            repo,
            branch,
            runner: &SeedRunner::host(),
            fetch: None,
        }),
    };
    let first_build = ScriptedBuild::ok();
    let started = Instant::now();
    let record = warm_lane(
        &lane,
        &provisioned(),
        &WarmStartSettings::from_host(),
        &host,
        &BuildGate::new(),
        &first_build,
        &clone_tree,
        |_| {},
    );
    eprintln!(
        "KT1727 lane seeded in {:?}: {}",
        started.elapsed(),
        serde_json::to_string_pretty(&record).unwrap()
    );
    let mut script = String::from("#!/bin/sh\nset -e\n");
    for call in first_build.calls() {
        for (name, value) in &call.env {
            script.push_str(&format!("export {name}='{}'\n", value.to_string_lossy()));
        }
        script.push_str(&format!(
            "cd '{}'\ncargo {} \"$@\"\n",
            call.cwd.display(),
            call.args.join(" ")
        ));
    }
    let path = lane.cargo_target_dir.join("kt1727-first-build.sh");
    std::fs::write(&path, script).unwrap();
    eprintln!("KT1727 first build written to {}", path.display());
}

#[test]
fn a_file_only_the_lane_holds_is_newer_than_every_unit_of_the_seed() {
    let fx = fixture();
    integration_repo(&fx);
    let lane = integration_lane(&fx, "kt-5", "integ");
    // A lane seed (`.env`, a generated asset): old, absent from the seed checkout.
    let lane_only = lane.worktree.join("backend/assets/generated.txt");
    std::fs::create_dir_all(lane_only.parent().unwrap()).unwrap();
    std::fs::write(&lane_only, "generated\n").unwrap();
    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    std::fs::File::options()
        .write(true)
        .open(&lane_only)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let started = SystemTime::now() - Duration::from_secs(2);

    let record = warm_from_integration(&fx, &lane, &SeedCargo::new(), &ScriptedBuild::ok());

    assert!(record.integration_seed.unwrap().used);
    let dated = std::fs::metadata(&lane_only).unwrap().modified().unwrap();
    assert!(dated >= started, "{dated:?} is older than the seed's units");
}

#[test]
fn a_root_a_validation_builds_unplanned_keeps_the_default_build_after_its_planned_ones() {
    let checkout = Path::new("/nowhere/checkout");
    let root = RustRoot {
        rel_dir: PathBuf::from("backend"),
        manifest_dir: checkout.join("backend"),
    };
    let planned = integration_plan();
    let mut keeping = integration_plan();
    keeping.default_roots = vec!["backend".into()];

    let only = first_build_commands_in(checkout, &root, Some(&planned));
    let both = first_build_commands_in(checkout, &root, Some(&keeping));

    assert_eq!(only.len(), 1);
    assert_eq!(both.len(), 2, "{both:?}");
    assert_eq!(both[0], only[0]);
    assert_eq!(both[1].0, checkout.join("backend"));
    assert_eq!(both[1].1[0], "test");
}

#[test]
fn the_refresh_after_an_integration_reads_the_tip_tree_not_the_main_checkout() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("README.md"), "readme\n").unwrap();
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-qm", "one"]);
    // Only the integration branch has the Rust root; the main checkout is elsewhere.
    git_in(&repo, &["checkout", "-qb", "integ"]);
    std::fs::create_dir_all(repo.join("backend/src")).unwrap();
    std::fs::write(
        repo.join("backend/Cargo.toml"),
        "[package]\nname = \"b\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(repo.join("backend/src/lib.rs"), "pub fn b() {}\n").unwrap();
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-qm", "backend"]);
    git_in(&repo, &["checkout", "-q", "main"]);
    let seed_cargo = SeedCargo::new();
    let runner = SeedRunner {
        mechanism: Arc::new(|| Ok(crate::core::task_worker_sandbox::Mechanism::Seatbelt)),
        inner: seed_cargo.clone(),
    };

    let outcome = refresh_integration_seed_with(
        &repo,
        "integ",
        &["cargo test --manifest-path backend/Cargo.toml --lib worktree".to_string()],
        &runner,
        &BuildGate::new(),
        None,
    );

    assert!(
        matches!(outcome, Some(SeedRefresh::Built { .. })),
        "{outcome:?}"
    );
    let builds = seed_cargo.builds();
    assert_eq!(builds.len(), 1, "{builds:?}");
    assert_eq!(
        builds[0].0.join(" "),
        "test --manifest-path backend/Cargo.toml --lib --no-run --locked --offline"
    );
}

// ─── KT-1727 second review ───────────────────────────────────────────────────

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_seed_target_that_gained_a_symlink_after_its_build_is_not_cloned() {
    let fx = fixture();
    integration_repo(&fx);
    let first = integration_lane(&fx, "kt-1", "integ");
    warm_from_integration(&fx, &first, &SeedCargo::new(), &ScriptedBuild::ok());
    let layout = integration_seed::SeedLayout::of(&fx.repo, "integ");
    let outside = fx.repo.join("target/outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, layout.target.join("debug/planted")).unwrap();
    let second = integration_lane(&fx, "kt-2", "integ");

    let record = warm_from_integration(&fx, &second, &SeedCargo::new(), &ScriptedBuild::ok());

    assert!(
        !matches!(
            record.seed,
            SeedOutcome::Cloned {
                kind: SeedSourceKind::IntegrationSeed,
                ..
            }
        ),
        "{record:?}"
    );
    assert!(
        !layout.root.join("seed.json").exists(),
        "the seed is dropped: {record:?}"
    );
    assert!(std::fs::symlink_metadata(second.cargo_target_dir.join("debug/planted")).is_err());
}

#[cfg(target_os = "macos")] // symlinks; APFS clonefile(2) NOFOLLOW
#[test]
fn a_clone_source_that_is_a_link_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let real = tmp.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::write(real.join("a.rlib"), "").unwrap();
    let link = tmp.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    assert!(clone_tree(&link, &tmp.path().join("through")).is_err());
    assert!(std::fs::symlink_metadata(tmp.path().join("through")).is_err());
    assert!(clone_tree(&real, &tmp.path().join("copy")).is_ok());
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn the_bootstrap_target_is_asked_only_in_a_plain_directory_of_the_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().canonicalize().unwrap().join("repo");
    let seed_checkout = integration_seed::seeds_dir(&repo).join("integ-x/checkout");
    std::fs::create_dir_all(seed_checkout.join("backend")).unwrap();
    std::fs::create_dir_all(repo.join("backend")).unwrap();
    std::os::unix::fs::symlink(&seed_checkout, repo.join("sneaky")).unwrap();

    assert!(bootstrap_dir(&repo, ".").is_some());
    assert_eq!(bootstrap_dir(&repo, "backend"), Some(repo.join("backend")));
    for refused in [
        "target/kronn-seed/integ-x/checkout",
        "../repo/backend",
        "/etc",
        "missing",
        "sneaky",
        "sneaky/backend",
    ] {
        assert_eq!(bootstrap_dir(&repo, refused), None, "{refused}");
    }
}

/// A repository whose `integ` branch alone has a Rust root in `backend/`.
fn integration_only_repo() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(repo.join("backend/src")).unwrap();
    git_in(&repo, &["init", "-q", "-b", "integ"]);
    std::fs::write(
        repo.join("backend/Cargo.toml"),
        "[package]\nname = \"b\"\nversion = \"0.1.0\"\n",
    )
    .unwrap();
    std::fs::write(repo.join("backend/src/lib.rs"), "pub fn b() {}\n").unwrap();
    std::fs::write(repo.join(".gitignore"), "/target/\n").unwrap();
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-qm", "backend"]);
    (tmp, repo)
}

#[test]
fn a_newer_integration_cancels_the_waiting_refresh_and_no_wait_holds_a_build_slot() {
    static GATE: BuildGate = BuildGate::new();
    let (_tmp, repo) = integration_only_repo();
    let layout = integration_seed::SeedLayout::of(&repo, "integ");
    std::fs::create_dir_all(&layout.root).unwrap();
    // A lane clones the seed meanwhile.
    let held = integration_seed::lock_shared(
        &layout,
        integration_seed::BRIEF_LOCK_WAIT,
        &CancellationToken::new(),
    )
    .unwrap()
    .unwrap();
    let start = |repo: PathBuf| {
        let (sent, outcome) = mpsc::channel();
        std::thread::spawn(move || {
            let runner = SeedRunner {
                mechanism: Arc::new(|| Ok(crate::core::task_worker_sandbox::Mechanism::Seatbelt)),
                inner: SeedCargo::new(),
            };
            let validations = ["cargo test --manifest-path backend/Cargo.toml --lib".to_string()];
            let _ = sent.send(refresh_integration_seed_with(
                &repo,
                "integ",
                &validations,
                &runner,
                &GATE,
                None,
            ));
        });
        outcome
    };

    let older = start(repo.clone());
    // Long enough for the refresh to reach its wait for the seed.
    let watched = Instant::now() + Duration::from_secs(3);
    while Instant::now() < watched {
        assert_eq!(
            GATE.running(),
            0,
            "the wait for the seed holds no build slot"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let newer = start(repo.clone());

    // KT-2226 — a green run returns in well under a second; the bounds below
    // only stop a hang, and are wide so a host running several lane builds at
    // once (the integration's) does not fail them.
    let older = older.recv_timeout(Duration::from_secs(60));
    assert!(
        matches!(&older, Ok(Some(SeedRefresh::Failed { reason })) if reason.contains("cancelled")),
        "{older:?}"
    );
    drop(held);
    let newer = newer.recv_timeout(Duration::from_secs(300));
    assert!(
        matches!(newer, Ok(Some(SeedRefresh::Built { .. }))),
        "{newer:?}"
    );
}

// ─── KT-1727 third review: live swaps ────────────────────────────────────────

/// A survivor of an earlier attempt in the same worktree swaps the lane target
/// for a link while the seed is cloned: the clone never lands through it.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_lane_target_swapped_for_a_link_during_the_clone_is_never_written_through() {
    let fx = fixture();
    integration_repo(&fx);
    let first = integration_lane(&fx, "kt-1", "integ");
    warm_from_integration(&fx, &first, &SeedCargo::new(), &ScriptedBuild::ok());
    let second = integration_lane(&fx, "kt-2", "integ");
    let victim = fx.repo.join("victim");
    std::fs::create_dir_all(&victim).unwrap();
    let lane_target = second.cargo_target_dir.clone();
    let swap_to = victim.clone();
    integration_seed::test_hook::set("lane-seed-cloned", move || {
        std::fs::create_dir_all(&lane_target).unwrap();
        let status = std::process::Command::new("sh")
            .args(["-c", "rm -rf \"$1\" && ln -s \"$2\" \"$1\"", "sh"])
            .arg(&lane_target)
            .arg(&swap_to)
            .status()
            .unwrap();
        assert!(status.success());
    });

    let record = warm_from_integration(&fx, &second, &SeedCargo::new(), &ScriptedBuild::ok());
    integration_seed::test_hook::clear();

    assert!(
        !matches!(
            record.seed,
            SeedOutcome::Cloned {
                kind: SeedSourceKind::IntegrationSeed,
                ..
            }
        ),
        "{record:?}"
    );
    assert!(
        std::fs::symlink_metadata(victim.join(DEBUG_DIR)).is_err(),
        "nothing landed through the link"
    );
    assert!(
        std::fs::symlink_metadata(&second.cargo_target_dir).is_ok_and(|meta| meta.is_symlink()),
        "the link itself is left for the lane's own clean-up"
    );
}

/// KT-2226 second review — a seed clone that returns after its warm-up was
/// given up on (the worker went on cold, or the execution was parked) moves
/// nothing into the lane: the worker, or a resumed warm-up, may be using it.
#[test]
fn a_seed_clone_that_returns_after_its_warm_up_was_given_up_leaves_the_lane_alone() {
    let fx = fixture();
    integration_repo(&fx);
    let first = integration_lane(&fx, "kt-1", "integ");
    warm_from_integration(&fx, &first, &SeedCargo::new(), &ScriptedBuild::ok());
    let second = integration_lane(&fx, "kt-2", "integ");
    // This thread is the warm-up's; its launch gives it up while it clones.
    let exec = format!("kt-2226-seed-given-up-{}", std::process::id());
    let beacon = warm_beacon::open(&exec, WarmingStepKind::SeedClone, Duration::from_secs(60));
    let lease = warm_beacon::Lease::new(&exec, beacon.generation());
    let _bound = warm_beacon::bind_thread(&lease);
    let given_up = lease.clone();
    integration_seed::test_hook::set("lane-seed-cloned", move || {
        warm_beacon::revoke(&given_up);
    });

    let record = warm_from_integration(&fx, &second, &SeedCargo::new(), &ScriptedBuild::ok());
    integration_seed::test_hook::clear();

    assert!(
        !matches!(record.seed, SeedOutcome::Cloned { .. }),
        "{record:?}"
    );
    assert!(
        !second.cargo_target_dir.join(DEBUG_DIR).exists(),
        "nothing was moved into the lane"
    );
}

/// KT-1727 third review — one real refresh: real cargo under the host's real
/// sandbox, a build script that leaves a `setsid` process writing its target.
/// Run by hand: `cargo test --lib -- --ignored a_real_seed_refresh`.
#[cfg(target_os = "macos")] // real cargo under sandbox-exec; fork and setsid
#[test]
#[ignore = "real cargo and Seatbelt: run by hand"]
fn a_real_seed_refresh_builds_under_the_host_sandbox() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().canonicalize().unwrap().join("repo");
    let build_rs = r#"
use std::process::Command;
fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(format!("{out}/gen.rs"), "pub const N: u32 = 7;").unwrap();
    let target = std::env::var("CARGO_TARGET_DIR").unwrap_or_default();
    // A process of its own session, still writing the target after the build.
    let _ = Command::new("python3")
        .args(["-c", "import os,sys,time\nif os.fork(): sys.exit(0)\nos.setsid()\nfor i in range(80):\n    try: open(os.path.join(sys.argv[1], 'late-%d' % i), 'w').close()\n    except OSError: pass\n    time.sleep(0.1)\n", &target])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
    println!("cargo:rerun-if-changed=build.rs");
}
"#;
    for (file, text) in [
        (
            "Cargo.toml",
            "[package]\nname = \"seedling\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        (
            "src/lib.rs",
            "include!(concat!(env!(\"OUT_DIR\"), \"/gen.rs\"));\n#[test]\nfn n() { assert_eq!(N, 7); }\n",
        ),
        ("build.rs", build_rs),
        (".gitignore", "/target/\n"),
    ] {
        let path = repo.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let lock = std::process::Command::new("cargo")
        .args(["generate-lockfile", "--offline"])
        .current_dir(&repo)
        .status()
        .unwrap();
    assert!(lock.success());
    git_in(&repo, &["init", "-q", "-b", "integ"]);
    git_in(&repo, &["add", "-A"]);
    git_in(&repo, &["commit", "-qm", "base"]);
    let validations = vec!["cargo test".to_string()];
    let runner = SeedRunner::host();
    let started = Instant::now();

    let outcome = refresh_integration_seed_with(
        &repo,
        "integ",
        &validations,
        &runner,
        &BuildGate::new(),
        None,
    );

    eprintln!("refresh: {outcome:?} in {:?}", started.elapsed());
    assert!(
        matches!(outcome, Some(SeedRefresh::Built { rebuilt: true, .. })),
        "{outcome:?}"
    );
    let layout = integration_seed::SeedLayout::of(&repo, "integ");
    let debug = layout.target.join("debug");
    let late = || {
        std::fs::read_dir(&layout.target)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with("late-"))
            .count()
    };
    let at_refresh = late();
    // The survivor writes for 8 s from its build script: it outlives the refresh.
    std::thread::sleep(Duration::from_secs(8));
    let entries: Vec<String> = std::fs::read_dir(&layout.root)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    eprintln!(
        "seed root: {entries:?}; late files at the refresh {at_refresh}, 8 s later {}; \
         fingerprints {}",
        late(),
        std::fs::read_dir(debug.join(".fingerprint"))
            .unwrap()
            .count()
    );
    assert!(debug.join(".fingerprint").is_dir());
    assert!(
        at_refresh < 80,
        "the survivor still ran at the refresh's end"
    );
    assert_eq!(late(), at_refresh, "the survivor wrote the kept target");
    assert!(
        !entries.iter().any(|name| name.starts_with("build-")),
        "{entries:?}"
    );
    // The lane's own build, from a clone, takes the seed's units as fresh.
    let again = refresh_integration_seed_with(
        &repo,
        "integ",
        &validations,
        &runner,
        &BuildGate::new(),
        None,
    );
    assert!(
        matches!(again, Some(SeedRefresh::Built { rebuilt: false, .. })),
        "{again:?}"
    );
}

/// KT-1727 fourth review — a main checkout target holding a symlink is not
/// cloned into a lane, as the integration seed and its bootstrap are not.
#[cfg(target_os = "macos")] // symlinks; APFS clonefile(2) NOFOLLOW
#[test]
fn a_main_checkout_target_holding_a_symlink_is_not_cloned_into_the_lane() {
    let fx = fixture();
    let source = fx.main_target();
    let outside = fx.repo.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::os::unix::fs::symlink(&outside, source.join("debug/deps/out")).unwrap();
    let lane = fx.lane("kt-r4-link", LOCK_A);
    let home = HomeKey::of(&lane, &provisioned());

    let (outcome, _, _) = seed_lane(&lane, &home, &[fx.target_root()], &clone_tree);

    assert!(
        matches!(&outcome, SeedOutcome::NoSource { reason } if reason.contains("symlink")),
        "{outcome:?}"
    );
    assert!(std::fs::symlink_metadata(lane.cargo_target_dir.join(DEBUG_DIR)).is_err());
}

// ─── KT-2131 ─────────────────────────────────────────────────────────────────

/// The worker plants a link to a file of the user's at the marker's staging
/// path; the next warm-up of the lane writes its marker without touching it.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn the_warm_marker_is_never_written_through_a_link_the_worker_planted() {
    let fx = fixture();
    let lane = fx.lane("kt-2131-marker", LOCK_A);
    let victim = fx.repo.join("zshrc");
    std::fs::write(&victim, "export MINE=1\n").unwrap();
    std::fs::create_dir_all(&lane.cargo_target_dir).unwrap();
    for planted in [format!("{WARM_MARKER}.tmp"), WARM_MARKER.to_string()] {
        let _ = std::fs::remove_file(lane.cargo_target_dir.join(&planted));
        std::os::unix::fs::symlink(&victim, lane.cargo_target_dir.join(&planted)).unwrap();

        warm(
            &lane,
            &ScriptedBuild::ok(),
            &RecordingClone::new(),
            &BuildGate::new(),
        );

        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "export MINE=1\n");
        let marker = std::fs::symlink_metadata(lane.cargo_target_dir.join(WARM_MARKER)).unwrap();
        assert!(
            marker.is_file(),
            "{planted}: the marker is a file of the lane"
        );
    }
}

// KT-2244 round 6.

/// How many survey passes a check runs, counted at the `lane-survey-pass` hook.
fn counting_survey_passes() -> std::rc::Rc<std::cell::Cell<usize>> {
    let passes = std::rc::Rc::new(std::cell::Cell::new(0));
    let counted = std::rc::Rc::clone(&passes);
    integration_seed::test_hook::set("lane-survey-pass", move || counted.set(counted.get() + 1));
    passes
}

fn with_check_limits<T>(limits: relocation::Limits, run: impl FnOnce() -> T) -> T {
    CHECK_LIMITS.with(|cell| cell.set(Some(limits)));
    let result = run();
    CHECK_LIMITS.with(|cell| cell.set(None));
    result
}

/// KT-2244 (round 6, S4) — a warm-up cancelled before its check runs no
/// survey: nothing is read under the Cargo locks for a warm-up that ends.
#[test]
fn a_check_cancelled_before_its_survey_surveys_nothing() {
    let fx = fixture();
    let (lane, gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-s");
    let passes = counting_survey_passes();
    let cancel = CancellationToken::new();
    cancel.cancel();

    let repair = relocate_present(&lane, &cancel);
    integration_seed::test_hook::clear();

    assert_eq!(passes.get(), 0, "{repair:?}");
    assert_eq!(
        repair.report().reason,
        Some(WarmingRelocationReason::Cancelled)
    );
    assert_eq!(
        std::fs::read_to_string(&embed).unwrap(),
        embed_naming(&gone, "utoipa-swagger-ui-eef5")
    );
}

/// KT-2244 (round 6, S4) — a survey that fails for good (its permissions) is
/// not run again: only an error that may pass is retried.
#[cfg(unix)] // permissions through std::os::unix
#[test]
fn a_survey_that_fails_with_eacces_runs_once() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture();
    let (lane, _gone, _embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-x");
    let deps = lane.cargo_target_dir.join("debug/deps");
    std::fs::set_permissions(&deps, std::fs::Permissions::from_mode(0o000)).unwrap();
    let passes = counting_survey_passes();

    let repair = relocate_present(&lane, &CancellationToken::new());

    integration_seed::test_hook::clear();
    std::fs::set_permissions(&deps, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(passes.get(), 1, "{repair:?}");
    assert_eq!(
        repair.report().reason,
        Some(WarmingRelocationReason::Unreadable)
    );
}

/// KT-2244 (round 6, S4) — one deadline bounds the whole check: a survey that
/// used it up leaves the relocation none.
#[cfg(unix)] // open_lane_debug requires a POSIX lane write root for relocation (KT-2244)
#[test]
fn the_relocation_shares_the_survey_deadline() {
    let fx = fixture();
    let (lane, gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-d");
    integration_seed::test_hook::set("lane-relocation-locked", || {
        std::thread::sleep(Duration::from_millis(1500))
    });
    let limits = relocation::Limits {
        time: Duration::from_millis(1000),
        ..relocation::Limits::default()
    };

    let repair = with_check_limits(limits, || {
        relocate_present(&lane, &CancellationToken::new())
    });
    integration_seed::test_hook::clear();

    assert!(
        matches!(&repair, PresentRepair::LeftAsIs(report)
            if report.reason == Some(WarmingRelocationReason::OverBudget)),
        "{repair:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&embed).unwrap(),
        embed_naming(&gone, "utoipa-swagger-ui-eef5")
    );
}

/// KT-2244 (round 6, S7) — a relocation a bound stopped half-way reports what
/// it did, and never that the lane is as it was.
#[cfg(unix)] // open_lane_debug requires a POSIX lane write root for relocation (KT-2244)
#[test]
fn a_relocation_stopped_by_a_bound_does_not_claim_the_lane_is_untouched() {
    let fx = fixture();
    let (lane, gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-p");
    let dep_info = lane
        .cargo_target_dir
        .join("debug/deps/utoipa-swagger-ui-eef5.d");
    // What the dep-info, rewritten first, takes: the embed.rs that follows
    // is past the bound.
    let first = std::fs::read_to_string(&dep_info)
        .unwrap()
        .replace(
            &gone.display().to_string(),
            &lane.cargo_target_dir.display().to_string(),
        )
        .len() as u64;
    let limits = relocation::Limits {
        written_bytes: first,
        ..relocation::Limits::default()
    };

    let repair = with_check_limits(limits, || {
        relocate_present(&lane, &CancellationToken::new())
    });

    assert_eq!(repair.status(), WarmingRelocationStatus::LeftAsIs);
    assert_eq!(repair.report().files, 1, "what is on disk: {repair:?}");
    assert!(note_of(&repair).contains("as far as it got"), "{repair:?}");
    assert!(!note_of(&repair).contains("as it is"), "{repair:?}");
    assert_eq!(
        std::fs::read_to_string(&embed).unwrap(),
        embed_naming(&gone, "utoipa-swagger-ui-eef5")
    );
}

/// KT-2244 (round 6, S3) — a removal that fails part-way never leaves the
/// lane a half-deleted `debug/`: it is moved aside whole first, Cargo's lock
/// files with it, then removed.
#[cfg(unix)] // permissions through std::os::unix
#[test]
fn a_removal_that_fails_part_way_leaves_debug_whole_or_gone() {
    use std::os::unix::fs::PermissionsExt;
    let fx = fixture();
    let (lane, _gone, _embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-h");
    let debug = lane.cargo_target_dir.join("debug");
    let sealed = debug.join("sealed");
    std::fs::create_dir_all(sealed.join("inner")).unwrap();
    let (deps, locked) = (debug.join("deps"), sealed.clone());
    integration_seed::test_hook::set("lane-relocation-locked", move || {
        // The relocation fails; the removal cannot finish either.
        std::fs::set_permissions(&deps, std::fs::Permissions::from_mode(0o555)).unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    });

    let repair = relocate_present(&lane, &CancellationToken::new());
    integration_seed::test_hook::clear();

    let mut aside = Vec::new();
    for entry in std::fs::read_dir(&lane.cargo_target_dir).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with("debug") {
            aside.push(entry.path());
        }
    }
    for dir in &aside {
        for sub in ["deps", "sealed"] {
            let _ = std::fs::set_permissions(dir.join(sub), std::fs::Permissions::from_mode(0o755));
        }
    }
    let whole = debug.join("deps").is_dir()
        && debug.join("sealed").is_dir()
        && [".cargo-lock", ".cargo-build-lock"]
            .iter()
            .all(|lock| debug.join(lock).is_file());
    assert!(!debug.exists() || whole, "half-deleted: {repair:?}");
    assert_eq!(
        repair.status(),
        WarmingRelocationStatus::Removed,
        "{repair:?}"
    );
    assert!(!debug.exists(), "{repair:?}");
}

/// KT-2244 (round 6, NIT 1) — a lock file with another name (a hard link to
/// a seed's or the owner's lock) is never locked: the lane is not checked.
#[cfg(unix)] // makes hard links and reads unix inode metadata
#[test]
fn a_hard_linked_lock_file_is_refused() {
    let fx = fixture();
    let (lane, gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-n");
    let outside = tempfile::tempdir().unwrap();
    let owners = outside.path().join(".cargo-lock");
    std::fs::write(&owners, "").unwrap();
    let lock = lane.cargo_target_dir.join("debug/.cargo-lock");
    let _ = std::fs::remove_file(&lock);
    std::fs::hard_link(&owners, &lock).unwrap();

    let repair = relocate_present(&lane, &CancellationToken::new());

    assert!(
        matches!(&repair, PresentRepair::NotChecked(report)
            if report.reason == Some(WarmingRelocationReason::Unreadable)),
        "{repair:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&embed).unwrap(),
        embed_naming(&gone, "utoipa-swagger-ui-eef5")
    );
}

/// KT-2244 (round 6, NIT 2) — `cp` says a full disk in the reader's language:
/// it runs in the C locale, so it is read as one in every locale.
#[cfg(unix)] // runs a POSIX shell script fixture
#[test]
fn a_full_disk_is_read_from_cp_in_any_locale() {
    let dir = tempfile::tempdir().unwrap();
    let cp = dir.path().join("cp");
    crate::core::test_mode::write_executable(
        &cp,
        "#!/bin/sh\nif [ \"$LC_ALL\" = C ]; then\n  echo \"cp: No space left on device\" >&2\n\
         else\n  echo \"cp: Plus d'espace disponible sur le peripherique\" >&2\nfi\nexit 1\n",
    );
    let source = dir.path().join("src");
    std::fs::create_dir_all(source.join("deps")).unwrap();

    let error = cp_reflink_tree(cp.as_os_str(), &source, &dir.path().join("dst")).unwrap_err();

    assert!(
        crate::core::integration_seed_relocate::out_of_space(&error),
        "{error}"
    );
}

/// KT-2244 (round 6, NIT 7) — a staging named for pid 0 is no live process's:
/// it is swept.
#[test]
fn a_staging_named_for_pid_0_is_swept() {
    let fx = fixture();
    integration_repo(&fx);
    let lane = integration_lane(&fx, "kt-2244-z", "integ");
    let seeding = fx.repo.join("target/.kronn-seeding");
    let zero = seeding.join(format!("{}~0-1", lane.name));
    std::fs::create_dir_all(zero.join("deps")).unwrap();

    assert!(private_staging(&lane).is_some());

    assert!(!zero.exists());
}

/// KT-2244 (round 6, NIT 13) — a lane target that is a regular file is no
/// lane target of the managed layout, not an unreadable one.
#[cfg(unix)] // the lane target is opened as a POSIX directory fd (rooted_fd)
#[test]
fn a_lane_target_that_is_a_regular_file_is_outside_the_layout() {
    let fx = fixture();
    let (lane, _gone, _embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-r");
    std::fs::remove_dir_all(&lane.cargo_target_dir).unwrap();
    std::fs::write(&lane.cargo_target_dir, "x").unwrap();

    let repair = relocate_present(&lane, &CancellationToken::new());

    assert!(
        matches!(&repair, PresentRepair::NotChecked(report)
            if report.reason == Some(WarmingRelocationReason::OutsideLayout)),
        "{repair:?}"
    );
}

/// KT-2244 (round 6, NIT 14) — a warm-up given up on between its own check and
/// the staging's says so, not that the lane has no main checkout.
#[test]
fn a_give_up_between_the_seed_checks_is_reported_as_given_up() {
    let fx = fixture();
    integration_repo(&fx);
    let lane = integration_lane(&fx, "kt-2244-q", "integ");
    let exec = format!("kt-2244-given-up-q-{}", std::process::id());
    let beacon = warm_beacon::open(&exec, WarmingStepKind::SeedClone, Duration::from_secs(60));
    let lease = warm_beacon::Lease::new(&exec, beacon.generation());
    let _bound = warm_beacon::bind_thread(&lease);
    let revoking = lease.clone();
    integration_seed::test_hook::set("lane-before-staging", move || {
        warm_beacon::revoke(&revoking);
    });

    let record = warm_from_integration(&fx, &lane, &SeedCargo::new(), &ScriptedBuild::ok());
    integration_seed::test_hook::clear();

    assert!(
        matches!(&record.seed, SeedOutcome::NoSource { reason } if reason == GIVEN_UP_SEEDING),
        "{:?}",
        record.seed
    );
}

/// KT-2244: an existing Windows lane must not be reported as checked
/// or repaired when the Unix Cargo relocation pass is unavailable.
#[cfg(windows)]
#[test]
fn windows_reports_a_lane_as_not_checked_and_preserves_its_files() {
    let fx = fixture();
    let (lane, gone, embed) = lane_naming_a_seed_build_directory(&fx, "kt-2244-win");
    assert!(lane.main_checkout.is_some());
    let repair = relocate_present(&lane, &CancellationToken::new());
    assert_eq!(repair.status(), WarmingRelocationStatus::NotChecked);
    assert_eq!(
        repair.report().reason,
        Some(WarmingRelocationReason::OutsideLayout)
    );
    assert!(repair.report().is_empty());
    assert_eq!(
        std::fs::read_to_string(&embed).unwrap(),
        embed_naming(&gone, "utoipa-swagger-ui-eef5")
    );
}
