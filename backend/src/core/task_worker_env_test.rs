use super::*;
use std::sync::Mutex;

/// A managed layout in a temp dir: `<repo>/.kronn/worktrees/task-kt-1246-abc12345`.
struct Fixture {
    _dir: tempfile::TempDir,
    repo: PathBuf,
    worktree: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().canonicalize().unwrap();
    let worktree = repo
        .join(".kronn")
        .join("worktrees")
        .join("task-kt-1246-abc12345");
    std::fs::create_dir_all(&worktree).unwrap();
    Fixture {
        _dir: dir,
        repo,
        worktree,
    }
}

impl Fixture {
    /// The main checkout has installed frontend dependencies, with vitest.
    fn with_main_node_modules(&self) -> PathBuf {
        let bin = self.repo.join("frontend").join("node_modules").join(".bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("vitest"), "#!/bin/sh\n").unwrap();
        self.repo.join("frontend").join("node_modules")
    }

    /// The worktree declares a frontend and a Rust crate (as the repo does).
    fn with_project_files(&self) {
        std::fs::create_dir_all(self.worktree.join("frontend")).unwrap();
        std::fs::write(self.worktree.join("frontend").join("package.json"), "{}").unwrap();
        std::fs::create_dir_all(self.worktree.join("backend")).unwrap();
        std::fs::write(self.worktree.join("backend").join("Cargo.toml"), "").unwrap();
        // Kronn's own shape: its backend configures nextest.
        std::fs::create_dir_all(self.worktree.join("backend").join(".config")).unwrap();
        std::fs::write(
            self.worktree
                .join("backend")
                .join(".config")
                .join("nextest.toml"),
            "",
        )
        .unwrap();
    }

    fn lane(&self) -> WorkerLane {
        WorkerLane::for_worktree(&self.worktree).unwrap()
    }
}

/// A fake `~/.cargo` with a registry and a git cache.
fn fake_cargo_home(with_registry: bool) -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    let cargo = home.path().join(".cargo");
    std::fs::create_dir_all(&cargo).unwrap();
    if with_registry {
        std::fs::create_dir_all(cargo.join("registry")).unwrap();
        std::fs::create_dir_all(cargo.join("git")).unwrap();
    }
    home
}

fn caches_of(home: &tempfile::TempDir, fx: &Fixture) -> SharedCaches {
    SharedCaches::from_roots(Some(home.path()), None, None, None, Some(&fx.repo))
}

/// Records every probe; fails the ones whose command line contains `fail_on`.
struct ScriptedRunner {
    calls: Mutex<Vec<ProbeCommand>>,
    fail_on: Option<&'static str>,
}

impl ScriptedRunner {
    fn passing() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            fail_on: None,
        }
    }

    fn failing_on(needle: &'static str) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            fail_on: Some(needle),
        }
    }
}

impl ProbeRunner for ScriptedRunner {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        self.calls.lock().unwrap().push(probe.clone());
        let line = format!("{} {}", probe.program, probe.args.join(" "));
        match self.fail_on {
            Some(needle) if line.contains(needle) => ProbeOutcome {
                success: false,
                detail: format!("scripted failure of `{line}`"),
            },
            _ => ProbeOutcome {
                success: true,
                detail: "1.2.3".into(),
            },
        }
    }
}

fn bind_ok() -> std::io::Result<u16> {
    Ok(40_123)
}

fn bind_refused() -> std::io::Result<u16> {
    Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
}

// ── Lane layout ──────────────────────────────────────────────────────────

#[test]
fn a_managed_worktree_gets_a_target_beside_the_repo_and_outside_backend() {
    let fx = fixture();
    let lane = fx.lane();

    assert_eq!(lane.name, "kt-1246-abc12345");
    assert_eq!(lane.main_checkout.as_deref(), Some(fx.repo.as_path()));
    assert_eq!(
        lane.cargo_target_dir,
        fx.repo.join("target").join("wt-kt-1246-abc12345")
    );
    assert!(
        !lane
            .cargo_target_dir
            .starts_with(fx.worktree.join("backend")),
        "a write under backend/ restarts the dev backend"
    );
    assert!(lane.cargo_home.starts_with(&lane.cargo_target_dir));
    assert!(lane.data_dir.starts_with(&fx.worktree));
    assert_eq!(
        lane.write_roots(),
        vec![fx.worktree.clone(), lane.cargo_target_dir.clone()]
    );
}

#[test]
fn an_unmanaged_directory_keeps_its_target_inside_itself() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = dir.path().canonicalize().unwrap();
    let lane = WorkerLane::for_worktree(&worktree).unwrap();

    assert_eq!(lane.main_checkout, None);
    assert!(lane.cargo_target_dir.starts_with(&worktree));
    assert_eq!(lane.write_roots(), vec![worktree]);
}

#[test]
fn the_lane_id_is_a_plain_path_segment() {
    let dir = tempfile::tempdir().unwrap();
    let worktree = dir.path().canonicalize().unwrap().join("task-a b;c$(x)");
    let lane = WorkerLane::for_worktree(&worktree).unwrap();

    assert_eq!(lane.name, "a_b_c__x_");
    assert!(WorkerLane::for_worktree(Path::new("relative/path")).is_err());
}

// ── Environment ──────────────────────────────────────────────────────────

fn env_value(env: &[(&'static str, OsString)], name: &str) -> Option<OsString> {
    env.iter()
        .find(|(candidate, _)| *candidate == name)
        .map(|(_, value)| value.clone())
}

#[test]
fn a_provisioned_lane_exports_data_dir_target_offline_and_cargo_home() {
    let fx = fixture();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let caches = caches_of(&home, &fx);
    let provisioned = lane.provision_with(&caches, false);
    let env = lane.env(&provisioned);

    assert_eq!(
        env_value(&env, KRONN_DATA_DIR_ENV),
        Some(lane.data_dir.clone().into_os_string())
    );
    assert_eq!(
        env_value(&env, CARGO_TARGET_DIR_ENV),
        Some(lane.cargo_target_dir.clone().into_os_string())
    );
    assert_eq!(
        env_value(&env, CARGO_NET_OFFLINE_ENV),
        Some(OsString::from("true"))
    );
    // The host's own home: a warm target is only reusable under the registry
    // paths it was built with (KT-1250), and the sandbox only reads it.
    assert_eq!(
        env_value(&env, CARGO_HOME_ENV),
        caches.cargo_home.clone().map(PathBuf::into_os_string)
    );
    assert!(lane.data_dir.is_dir(), "the scratch data dir exists");
    assert!(lane.cargo_target_dir.is_dir());
}

/// KT-1634 — one budget bounds Cargo, every Rust test binary and vitest.
#[test]
fn the_build_budget_bounds_every_tool_from_one_job_count() {
    let env = build_budget_env(4);
    for name in [
        CARGO_BUILD_JOBS_ENV,
        RUST_TEST_THREADS_ENV,
        NEXTEST_TEST_THREADS_ENV,
        VITEST_MAX_WORKERS_ENV,
    ] {
        assert_eq!(env_value(&env, name), Some(OsString::from("4")), "{name}");
    }
    // `make -j` changes what a non-parallel-safe Makefile does: never a default.
    assert_eq!(env_value(&env, "MAKEFLAGS"), None);
    assert_eq!(env.len(), 4);
    // A budget is never zero: zero threads is not "unbounded" to every tool.
    let floor = build_budget_env(0);
    assert_eq!(env_value(&floor, RUST_TEST_THREADS_ENV), Some("1".into()));
}

#[test]
fn the_lane_environment_carries_the_whole_budget_of_the_host() {
    let fx = fixture();
    let lane = fx.lane();
    let provisioned = lane.provision_with(&SharedCaches::default(), false);
    let env = lane.env(&provisioned);
    let jobs = crate::core::task_worker_lane_settings::worker_build_jobs().to_string();
    for (name, expected) in build_budget_env(jobs.parse().unwrap()) {
        assert_eq!(env_value(&env, name), Some(expected), "{name}");
    }
    assert_eq!(env_value(&env, "MAKEFLAGS"), None);
}

/// The environment a command carries, by name.
fn command_env_of(command: &std::process::Command) -> std::collections::HashMap<String, OsString> {
    command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_str()?.to_string(), value?.to_owned())))
        .collect()
}

/// A worktree as Git lays it out: `.git` is a file, not a directory.
fn linked_worktree_fixture() -> Fixture {
    let fx = fixture();
    std::fs::write(
        fx.worktree.join(".git"),
        "gitdir: /repo/.git/worktrees/task\n",
    )
    .unwrap();
    fx
}

#[test]
fn apply_build_budget_sets_every_variable_on_a_worktree_command() {
    let fx = linked_worktree_fixture();
    let mut command = std::process::Command::new("true");
    apply_build_budget_with(&mut command, &fx.worktree, build_budget_env(3), &|_| None);
    let set = command_env_of(&command);
    for name in [
        CARGO_BUILD_JOBS_ENV,
        RUST_TEST_THREADS_ENV,
        NEXTEST_TEST_THREADS_ENV,
        VITEST_MAX_WORKERS_ENV,
    ] {
        assert_eq!(set.get(name), Some(&OsString::from("3")), "{name}: {set:?}");
    }
    assert!(!set.contains_key("MAKEFLAGS"), "{set:?}");
}

/// The nothing-is-clobbered guarantee is a rule here, not an accident of what
/// the environment allow-list happens to omit.
#[test]
fn an_explicit_value_wins_over_the_build_budget() {
    let fx = linked_worktree_fixture();

    // The command already carries the name: it is kept.
    let mut command = std::process::Command::new("true");
    command.env(RUST_TEST_THREADS_ENV, "99");
    apply_build_budget_with(&mut command, &fx.worktree, build_budget_env(3), &|_| None);
    let set = command_env_of(&command);
    assert_eq!(set[RUST_TEST_THREADS_ENV], OsString::from("99"));
    assert_eq!(set[CARGO_BUILD_JOBS_ENV], OsString::from("3"));

    // The operator set the name: their value reaches the agent, the rest is budgeted.
    let mut command = std::process::Command::new("true");
    let operator = |name: &str| (name == VITEST_MAX_WORKERS_ENV).then(|| OsString::from("7"));
    apply_build_budget_with(&mut command, &fx.worktree, build_budget_env(3), &operator);
    let set = command_env_of(&command);
    assert_eq!(set[VITEST_MAX_WORKERS_ENV], OsString::from("7"));
    assert_eq!(set[NEXTEST_TEST_THREADS_ENV], OsString::from("3"));

    // An empty operator value is not a value.
    let mut command = std::process::Command::new("true");
    apply_build_budget_with(&mut command, &fx.worktree, build_budget_env(3), &|_| {
        Some(OsString::new())
    });
    assert_eq!(command_env_of(&command)[CARGO_BUILD_JOBS_ENV], "3");
}

/// A discussion on the main checkout (`.git` is a directory) or outside any
/// repository is not an agent on a project worktree: it keeps its environment.
#[test]
fn the_build_budget_is_only_for_agents_on_a_worktree() {
    let fx = fixture();
    let mut command = std::process::Command::new("true");

    apply_build_budget_with(&mut command, &fx.worktree, build_budget_env(3), &|_| None);
    assert!(command_env_of(&command).is_empty(), "no .git at all");

    std::fs::create_dir(fx.worktree.join(".git")).unwrap();
    apply_build_budget_with(&mut command, &fx.worktree, build_budget_env(3), &|_| None);
    assert!(command_env_of(&command).is_empty(), "a main checkout");
    assert!(!is_linked_worktree(&fx.worktree));
}

/// A `.git` file is not enough: a submodule and a `--separate-git-dir` clone have
/// one too, and are not worktrees. Only `gitdir: <common>/worktrees/<name>` is.
#[test]
fn only_a_worktrees_gitdir_makes_a_linked_worktree() {
    let fx = fixture();
    let dot_git = fx.worktree.join(".git");
    let linked = |pointer: &str| {
        std::fs::write(&dot_git, pointer).unwrap();
        is_linked_worktree(&fx.worktree)
    };

    assert!(linked("gitdir: /repo/.git/worktrees/task\n"));
    assert!(linked("gitdir: ../../../.git/worktrees/task"), "relative");
    assert!(
        linked("gitdir: /repo/.git/worktrees/task/\n"),
        "trailing slash"
    );
    assert!(
        linked("gitdir: /repo/.git/modules/sub/worktrees/task\n"),
        "a worktree of a submodule is still a worktree"
    );

    assert!(!linked("gitdir: /repo/.git/modules/sub\n"), "a submodule");
    assert!(
        !linked("gitdir: ../.git/modules/sub\n"),
        "a relative submodule"
    );
    assert!(
        !linked("gitdir: /elsewhere/clone.git\n"),
        "--separate-git-dir"
    );
    assert!(!linked("gitdir: /repo/.git/worktrees\n"), "no entry name");
    assert!(
        !linked("gitdir: /repo/.git/worktrees/task/sub\n"),
        "too deep"
    );
    assert!(!linked("gitdir:\n"), "empty");
    assert!(!linked("not a pointer\n"), "no gitdir line");

    let mut command = std::process::Command::new("true");
    std::fs::write(&dot_git, "gitdir: /repo/.git/modules/sub\n").unwrap();
    apply_build_budget_with(&mut command, &fx.worktree, build_budget_env(3), &|_| None);
    assert!(
        command_env_of(&command).is_empty(),
        "a submodule gets no budget"
    );
}

#[test]
fn a_private_cargo_home_can_still_be_requested() {
    let fx = fixture();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let caches = caches_of(&home, &fx);

    let provisioned = lane.provision_with(&caches, true);
    let env = lane.env(&provisioned);

    assert!(provisioned.cargo_home_ready);
    assert_eq!(provisioned.shared_cargo_home, None);
    assert_eq!(
        env_value(&env, CARGO_HOME_ENV),
        Some(lane.cargo_home.clone().into_os_string())
    );
    assert!(lane.cargo_home.join("registry").exists());
}

/// A worker that starts a Kronn or a Vite gets its own ports: never the
/// host's backend (3140) or UI (5173), and its Vite proxies to its own backend.
#[test]
fn a_lane_serves_on_its_own_ports_never_the_hosts() {
    let fx = fixture();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let env = lane.env(&lane.provision(&caches_of(&home, &fx)));
    let (backend, vite) = lane.ports();

    assert_eq!(
        env_value(&env, KRONN_PORT_ENV),
        Some(OsString::from(backend.to_string()))
    );
    assert_eq!(
        env_value(&env, VITE_BACKEND_URL_ENV),
        Some(OsString::from(format!("http://127.0.0.1:{backend}")))
    );
    // The MCP bridge reaches the host Kronn through KRONN_BACKEND_URL: a lane
    // that set it cut every worker off from task_exec_deliver.
    assert_eq!(env_value(&env, "KRONN_BACKEND_URL"), None);
    for (name, _) in &env {
        assert!(
            !crate::acp::bridge_env::PLAIN.contains(name)
                && !crate::acp::bridge_env::SECRET.contains(name),
            "the lane must never override the MCP bridge's {name}"
        );
    }
    assert_eq!(
        env_value(&env, VITE_DEV_PORT_ENV),
        Some(OsString::from(vite.to_string()))
    );
    assert_ne!(backend, vite);
    assert_eq!(lane.ports(), (backend, vite), "stable for a lane");
    // Vite caches under the lane (node_modules is a read-only link) and the
    // e2e Chromium runs in the mode the sandbox allows.
    let cache = env_value(&env, VITE_CACHE_DIR_ENV).expect("a lane Vite cache");
    assert!(std::path::Path::new(&cache).starts_with(&lane.data_dir));
    assert_eq!(
        env_value(&env, E2E_CHROMIUM_SINGLE_PROCESS_ENV),
        Some(OsString::from("1"))
    );

    // Across many lanes: always in the lane range, and lanes rarely collide.
    let mut seen = std::collections::HashSet::new();
    for n in 0..200 {
        let mut other = lane.clone();
        other.name = format!("kt-{n}-abcdef12");
        let (backend, vite) = other.ports();
        for port in [backend, vite] {
            assert!((20_000..50_000).contains(&port), "{port}");
            assert!(port != 3140 && port != 5173);
        }
        seen.insert(backend);
    }
    assert!(seen.len() > 190, "lane ports spread: {}", seen.len());
}

#[test]
fn without_a_registry_cache_cargo_home_is_left_to_the_host_default() {
    let fx = fixture();
    let home = fake_cargo_home(false);
    let lane = fx.lane();
    let provisioned = lane.provision(&caches_of(&home, &fx));
    let env = lane.env(&provisioned);

    assert!(!provisioned.cargo_home_ready);
    assert_eq!(env_value(&env, CARGO_HOME_ENV), None);
    assert!(env_value(&env, CARGO_NET_OFFLINE_ENV).is_some());
}

#[test]
fn the_launch_environment_reaches_the_spawned_command() {
    let fx = fixture();
    let mut command = std::process::Command::new("true");
    apply_launch_env(&mut command, &fx.worktree);

    let envs: std::collections::BTreeMap<_, _> = command
        .get_envs()
        .filter_map(|(name, value)| Some((name.to_str()?.to_string(), value?.to_owned())))
        .collect();
    let lane = fx.lane();
    assert_eq!(
        envs.get(KRONN_DATA_DIR_ENV),
        Some(&lane.data_dir.clone().into_os_string())
    );
    assert_eq!(
        envs.get(CARGO_TARGET_DIR_ENV),
        Some(&lane.cargo_target_dir.clone().into_os_string())
    );
    assert_eq!(
        envs.get(CARGO_NET_OFFLINE_ENV),
        Some(&OsString::from("true"))
    );
}

// ── Provisioning ─────────────────────────────────────────────────────────

#[test]
fn frontend_deps_are_linked_entry_by_entry_and_never_a_write_root() {
    let fx = fixture();
    fx.with_project_files();
    let source = fx.with_main_node_modules();
    // What a run of the main checkout's Vite left: it must not be shared.
    std::fs::create_dir_all(source.join(".vite-temp")).unwrap();
    std::fs::create_dir_all(source.join("react")).unwrap();
    let home = fake_cargo_home(true);
    let lane = fx.lane();

    let provisioned = lane.provision(&caches_of(&home, &fx));

    let modules = fx.worktree.join("frontend").join("node_modules");
    assert_eq!(
        provisioned.frontend_deps,
        FrontendDeps::Linked(source.clone())
    );
    // A real directory (so Vite's config loader can write its bundle there),
    // whose entries are the read-only links.
    let metadata = std::fs::symlink_metadata(&modules).unwrap();
    assert!(metadata.is_dir() && !metadata.file_type().is_symlink());
    assert_eq!(
        std::fs::read_link(modules.join("react")).unwrap(),
        source.join("react")
    );
    assert!(modules.join(".bin").join("vitest").exists());
    assert!(!modules.join(".vite-temp").exists());
    // KT-1266: the config bundle's directory is writable, and lands in the lane.
    std::fs::create_dir_all(modules.join(".vite-temp")).unwrap();
    std::fs::write(modules.join(".vite-temp").join("vite.config.ts.mjs"), "x").unwrap();
    assert!(!source
        .join(".vite-temp")
        .join("vite.config.ts.mjs")
        .exists());
    // Read-only: what the entries resolve to is outside every write root, so
    // the sandbox refuses a write through them.
    for root in lane.write_roots() {
        assert!(!source.starts_with(&root), "{source:?} is under {root:?}");
    }
    assert!(lane.read_roots(&caches_of(&home, &fx)).contains(&source));
}

#[cfg(unix)] // creates symlinks through std::os::unix; runs a POSIX shell script fixture
#[test]
fn a_whole_directory_link_from_before_is_replaced_by_the_layer() {
    let fx = fixture();
    fx.with_project_files();
    let source = fx.with_main_node_modules();
    let modules = fx.worktree.join("frontend").join("node_modules");
    std::os::unix::fs::symlink(&source, &modules).unwrap();
    let home = fake_cargo_home(true);

    let provisioned = fx.lane().provision(&caches_of(&home, &fx));

    assert_eq!(provisioned.frontend_deps, FrontendDeps::Linked(source));
    assert!(!std::fs::symlink_metadata(&modules)
        .unwrap()
        .file_type()
        .is_symlink());
    std::fs::create_dir_all(modules.join(".vite-temp")).unwrap();
}

#[test]
fn a_package_installed_in_the_main_checkout_since_is_linked_on_the_next_launch() {
    let fx = fixture();
    fx.with_project_files();
    let source = fx.with_main_node_modules();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    lane.provision(&caches_of(&home, &fx));
    std::fs::create_dir_all(source.join("zod")).unwrap();

    let second = lane.provision(&caches_of(&home, &fx));

    assert_eq!(second.frontend_deps, FrontendDeps::AlreadyPresent);
    assert!(fx
        .worktree
        .join("frontend")
        .join("node_modules")
        .join("zod")
        .exists());
}

#[test]
fn an_entry_the_lane_already_has_does_not_stop_the_entries_after_it() {
    let fx = fixture();
    let source = fx.with_main_node_modules();
    for name in ["aaa", "mmm", "zzz"] {
        std::fs::create_dir_all(source.join(name)).unwrap();
    }
    let destination = fx.worktree.join("frontend").join("node_modules");
    // The lane already holds a real directory under one of the names.
    std::fs::create_dir_all(destination.join("mmm")).unwrap();

    let result = link_entries(&source, &destination);

    assert!(result.is_err(), "the conflict is reported");
    assert!(std::fs::symlink_metadata(destination.join("mmm"))
        .unwrap()
        .is_dir());
    for name in ["aaa", "zzz", ".bin"] {
        assert!(
            std::fs::symlink_metadata(destination.join(name))
                .unwrap()
                .file_type()
                .is_symlink(),
            "{name} must be linked whatever the directory order"
        );
    }
}

#[test]
fn provisioning_twice_is_idempotent() {
    let fx = fixture();
    fx.with_project_files();
    fx.with_main_node_modules();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let caches = caches_of(&home, &fx);

    let first = lane.provision(&caches);
    let second = lane.provision(&caches);

    assert!(matches!(first.frontend_deps, FrontendDeps::Linked(_)));
    // The second pass sees the first one's link and leaves it.
    assert_eq!(second.frontend_deps, FrontendDeps::AlreadyPresent);
    assert!(second.cargo_home_ready);
    assert!(second.warnings.is_empty(), "{:?}", second.warnings);
}

#[test]
fn an_existing_node_modules_directory_is_left_alone() {
    let fx = fixture();
    fx.with_project_files();
    fx.with_main_node_modules();
    let own = fx.worktree.join("frontend").join("node_modules");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("marker"), "mine").unwrap();
    let home = fake_cargo_home(true);

    let provisioned = fx.lane().provision(&caches_of(&home, &fx));

    assert_eq!(provisioned.frontend_deps, FrontendDeps::AlreadyPresent);
    assert_eq!(std::fs::read_to_string(own.join("marker")).unwrap(), "mine");
}

#[test]
fn a_missing_source_or_frontend_is_reported_not_installed() {
    let fx = fixture();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    // No frontend at all.
    assert_eq!(
        lane.provision(&caches_of(&home, &fx)).frontend_deps,
        FrontendDeps::NotApplicable
    );
    // A frontend, but nothing installed in the main checkout: no network install.
    fx.with_project_files();
    let provisioned = lane.provision(&caches_of(&home, &fx));
    assert_eq!(provisioned.frontend_deps, FrontendDeps::SourceMissing);
    assert!(!fx.worktree.join("frontend").join("node_modules").exists());
}

#[test]
fn cargo_home_links_the_caches_but_never_credentials() {
    let fx = fixture();
    let home = fake_cargo_home(true);
    let cargo = home.path().join(".cargo");
    std::fs::write(cargo.join("config.toml"), "[net]\n").unwrap();
    std::fs::write(cargo.join("credentials.toml"), "token = \"x\"\n").unwrap();
    let lane = fx.lane();

    let provisioned = lane.provision(&caches_of(&home, &fx));

    assert!(provisioned.cargo_home_ready);
    assert!(lane.cargo_home.join("registry").exists());
    assert!(lane.cargo_home.join("git").exists());
    assert!(lane.cargo_home.join("config.toml").exists());
    assert!(
        std::fs::symlink_metadata(lane.cargo_home.join("credentials.toml")).is_err(),
        "credentials are not part of the lane"
    );
}

fn git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=kronn-test",
            "-c",
            "user.email=kronn-test@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// The lane must not make either checkout dirty: the integration preflight
/// refuses a dirty target, and a delivery requires a clean worktree.
#[test]
fn the_lane_leaves_the_main_checkout_and_the_worktree_clean() {
    let fx = fixture();
    // A project that ignores `node_modules/` (directories only) and has no
    // `/target/` rule at all: the worst case for both new paths.
    std::fs::write(fx.repo.join(".gitignore"), "node_modules/\n.kronn/\n").unwrap();
    std::fs::create_dir_all(fx.repo.join("frontend")).unwrap();
    std::fs::write(fx.repo.join("frontend").join("package.json"), "{}").unwrap();
    git(&fx.repo, &["init", "-q", "-b", "main"]);
    git(&fx.repo, &["add", "-A"]);
    git(&fx.repo, &["commit", "-q", "-m", "init"]);
    // `fixture()` pre-created the directory; git wants to create it itself.
    std::fs::remove_dir_all(&fx.worktree).unwrap();
    git(
        &fx.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "kt-1246",
            fx.worktree.to_str().unwrap(),
        ],
    );
    fx.with_main_node_modules();
    let home = fake_cargo_home(true);

    let provisioned = fx.lane().provision(&caches_of(&home, &fx));

    assert!(
        matches!(provisioned.frontend_deps, FrontendDeps::Linked(_)),
        "{provisioned:?}"
    );
    assert!(fx.lane().cargo_target_dir.is_dir());
    assert_eq!(
        git(&fx.repo, &["status", "--porcelain"]),
        "",
        "main checkout"
    );
    assert_eq!(
        git(&fx.worktree, &["status", "--porcelain"]),
        "",
        "worktree"
    );
    // Provisioning again writes nothing new.
    fx.lane().provision(&caches_of(&home, &fx));
    assert_eq!(git(&fx.repo, &["status", "--porcelain"]), "");
}

/// KT-1595 round 5 (NEW-2): provisioning runs on every worker launch, so after
/// an agent. A worker that rewrote `<lane>/.git` to name another repository
/// must not get Kronn's exclude rules appended there.
#[test]
fn a_lane_whose_git_pointer_was_moved_gets_no_exclude_written_elsewhere() {
    let fx = fixture();
    std::fs::write(fx.repo.join(".gitignore"), "node_modules/\n.kronn/\n").unwrap();
    std::fs::create_dir_all(fx.repo.join("frontend")).unwrap();
    std::fs::write(fx.repo.join("frontend").join("package.json"), "{}").unwrap();
    git(&fx.repo, &["init", "-q", "-b", "main"]);
    git(&fx.repo, &["add", "-A"]);
    git(&fx.repo, &["commit", "-q", "-m", "init"]);
    std::fs::remove_dir_all(&fx.worktree).unwrap();
    git(
        &fx.repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "kt-1246",
            fx.worktree.to_str().unwrap(),
        ],
    );
    fx.with_main_node_modules();
    let victim = tempfile::tempdir().unwrap();
    let victim = victim.path().canonicalize().unwrap();
    git(&victim, &["init", "-q", "-b", "main"]);
    std::fs::write(
        fx.worktree.join(".git"),
        format!("gitdir: {}\n", victim.join(".git").display()),
    )
    .unwrap();
    let home = fake_cargo_home(true);

    fx.lane().provision(&caches_of(&home, &fx));

    let exclude = std::fs::read_to_string(victim.join(".git/info/exclude")).unwrap_or_default();
    assert!(
        !exclude.contains("node_modules") && !exclude.contains("target"),
        "another repository's exclude was written: {exclude}"
    );
    // The registered checkout's own rule is still written, from the registry
    // and not from what the lane's pointer says.
    let main_exclude = std::fs::read_to_string(fx.repo.join(".git/info/exclude")).unwrap();
    assert!(main_exclude.contains("/target/wt-*/"), "{main_exclude}");
}

/// KT-1595 round 7 (B3): a registered checkout that is itself a LINKED
/// worktree keeps `info/exclude` in the main repository's git directory. The
/// lane rules go there, resolved from the registered checkout (never the lane),
/// instead of being dropped because `<checkout>/.git` is a file.
#[test]
fn a_registered_linked_worktree_gets_the_lane_excludes_in_the_common_dir() {
    let main = tempfile::tempdir().unwrap();
    let main = main.path().canonicalize().unwrap();
    std::fs::write(main.join(".gitignore"), "node_modules/\n.kronn/\n").unwrap();
    std::fs::create_dir_all(main.join("frontend")).unwrap();
    std::fs::write(main.join("frontend").join("package.json"), "{}").unwrap();
    git(&main, &["init", "-q", "-b", "main"]);
    git(&main, &["add", "-A"]);
    git(&main, &["commit", "-q", "-m", "init"]);
    let holder = tempfile::tempdir().unwrap();
    let registered = holder.path().canonicalize().unwrap().join("registered");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "reg",
            registered.to_str().unwrap(),
        ],
    );
    assert!(registered.join(".git").is_file());
    let lane = registered
        .join(".kronn")
        .join("worktrees")
        .join("task-kt-1246-abc12345");
    git(
        &registered,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "kt-1246",
            lane.to_str().unwrap(),
        ],
    );
    let bin = registered
        .join("frontend")
        .join("node_modules")
        .join(".bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("vitest"), "#!/bin/sh\n").unwrap();
    let home = fake_cargo_home(true);
    let lane_env = WorkerLane::for_worktree(&lane).unwrap();
    assert_eq!(
        lane_env.main_checkout.as_deref(),
        Some(registered.as_path())
    );
    let caches = SharedCaches::from_roots(Some(home.path()), None, None, None, Some(&registered));

    let provisioned = lane_env.provision(&caches);

    let exclude = std::fs::read_to_string(main.join(".git/info/exclude")).unwrap_or_default();
    assert!(exclude.contains("/target/wt-*/"), "{exclude}");
    assert!(
        !provisioned
            .warnings
            .iter()
            .any(|w| w.contains("cannot ignore")),
        "{:?}",
        provisioned.warnings
    );
}

/// KT-1595 round 7 (B3): a project below the repository top has no `.git` of
/// its own. The lane rule is written to the repository's exclude, anchored
/// under the project's prefix, instead of being dropped.
#[test]
fn a_project_below_the_repo_top_gets_the_lane_exclude_under_its_prefix() {
    let top = tempfile::tempdir().unwrap();
    let top = top.path().canonicalize().unwrap();
    let project = top.join("app");
    std::fs::create_dir_all(&project).unwrap();
    std::fs::write(project.join("README.md"), "x\n").unwrap();
    git(&top, &["init", "-q", "-b", "main"]);
    git(&top, &["add", "-A"]);
    git(&top, &["commit", "-q", "-m", "init"]);
    let lane = project
        .join(".kronn")
        .join("worktrees")
        .join("task-kt-1246-abc12345");
    git(
        &top,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "kt-1246",
            lane.to_str().unwrap(),
        ],
    );
    let home = fake_cargo_home(true);
    let lane_env = WorkerLane::for_worktree(&lane).unwrap();
    assert_eq!(lane_env.main_checkout.as_deref(), Some(project.as_path()));
    let caches = SharedCaches::from_roots(Some(home.path()), None, None, None, Some(&project));

    let provisioned = lane_env.provision(&caches);

    let exclude = std::fs::read_to_string(top.join(".git/info/exclude")).unwrap_or_default();
    assert!(exclude.contains("/app/target/wt-*/"), "{exclude}");
    assert!(
        !provisioned
            .warnings
            .iter()
            .any(|w| w.contains("cannot ignore")),
        "{:?}",
        provisioned.warnings
    );
    assert!(!project.join(".git").exists());
}

#[test]
fn shared_caches_keep_only_what_exists() {
    let fx = fixture();
    let home = tempfile::tempdir().unwrap();
    let none = SharedCaches::from_roots(Some(home.path()), None, None, None, Some(&fx.repo));
    assert_eq!(none, SharedCaches::default());

    std::fs::create_dir_all(home.path().join(".cargo").join("registry")).unwrap();
    std::fs::create_dir_all(fx.repo.join(".pnpm-store")).unwrap();
    let found = SharedCaches::from_roots(Some(home.path()), None, None, None, Some(&fx.repo));
    assert!(found.cargo_registry().is_some());
    assert_eq!(found.cargo_git(), None);
    assert_eq!(found.pnpm_stores.len(), 1);
}

// ── Smoke check ──────────────────────────────────────────────────────────

fn ready_lane() -> (Fixture, tempfile::TempDir, WorkerLane, Provisioned) {
    let fx = fixture();
    fx.with_project_files();
    fx.with_main_node_modules();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let provisioned = lane.provision(&caches_of(&home, &fx));
    (fx, home, lane, provisioned)
}

#[test]
fn a_healthy_lane_records_every_capability_with_its_reason() {
    let (_fx, _home, lane, provisioned) = ready_lane();
    let runner = ScriptedRunner::passing();

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(capabilities.rust_tests.available, "{capabilities:?}");
    assert!(capabilities.frontend_tests.available, "{capabilities:?}");
    assert!(capabilities.port_binding.available, "{capabilities:?}");
    assert!(capabilities.rust_tests.reason.contains("nextest"));
    assert!(capabilities.frontend_tests.reason.contains("vitest 1.2.3"));
    assert!(capabilities.port_binding.reason.contains("40123"));

    let calls = runner.calls.lock().unwrap();
    let lines: Vec<String> = calls
        .iter()
        .map(|call| format!("{} {}", call.program, call.args.join(" ")))
        .collect();
    assert_eq!(lines[0], "cargo nextest --version");
    assert_eq!(lines[1], "cargo fetch --offline --locked");
    assert!(
        lines[2].ends_with("node_modules/.bin/vitest --version"),
        "{lines:?}"
    );
    // Every probe runs with the worker's own lane environment.
    for call in calls.iter() {
        let names: Vec<&str> = call.env.iter().map(|(name, _)| name.as_str()).collect();
        for expected in [
            KRONN_DATA_DIR_ENV,
            CARGO_TARGET_DIR_ENV,
            CARGO_NET_OFFLINE_ENV,
        ] {
            assert!(names.contains(&expected), "{call:?} lacks {expected}");
        }
    }
}

#[test]
fn a_failing_nextest_marks_rust_unavailable_and_says_why() {
    let (_fx, _home, lane, provisioned) = ready_lane();
    let runner = ScriptedRunner::failing_on("nextest");

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(!capabilities.rust_tests.available);
    assert!(
        capabilities
            .rust_tests
            .reason
            .contains("cargo nextest --version"),
        "{}",
        capabilities.rust_tests.reason
    );
    assert!(
        capabilities.frontend_tests.available,
        "frontend is independent"
    );
    // The offline fetch is not attempted once nextest is known missing.
    // nextest, then the frontend's two probes; never the offline fetch.
    assert_eq!(runner.calls.lock().unwrap().len(), 3);
}

/// KT-1747 review — a Cargo project that does not configure nextest tests with
/// `cargo test`: a host without nextest must not turn its Rust line red (the
/// brief would then tell the worker to skip tests that run).
#[test]
fn a_cargo_project_that_does_not_configure_nextest_is_probed_for_cargo_test() {
    let fx = fixture();
    std::fs::create_dir_all(fx.worktree.join("redis-flush")).unwrap();
    std::fs::write(
        fx.worktree.join("redis-flush").join("Cargo.toml"),
        "[package]\nname = \"redis-flush\"\n",
    )
    .unwrap();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let provisioned = lane.provision(&caches_of(&home, &fx));
    let runner = ScriptedRunner::failing_on("nextest");

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(
        capabilities.rust_tests.available,
        "{:?}",
        capabilities.rust_tests
    );
    assert!(
        capabilities.rust_tests.reason.contains("cargo test"),
        "{}",
        capabilities.rust_tests.reason
    );
    let calls = runner.calls.lock().unwrap();
    assert!(
        !calls
            .iter()
            .any(|call| call.args.iter().any(|arg| arg == "nextest")),
        "nextest was probed for a project that does not use it"
    );
}

#[test]
fn an_offline_cache_gap_marks_rust_unavailable() {
    let (_fx, _home, lane, provisioned) = ready_lane();
    let runner = ScriptedRunner::failing_on("fetch");

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(!capabilities.rust_tests.available);
    assert!(capabilities
        .rust_tests
        .reason
        .contains("offline dependency resolution failed"));
}

#[test]
fn a_failing_vitest_marks_frontend_unavailable() {
    let (_fx, _home, lane, provisioned) = ready_lane();
    let runner = ScriptedRunner::failing_on("vitest");

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(!capabilities.frontend_tests.available);
    assert!(capabilities
        .frontend_tests
        .reason
        .contains("vitest --version"));
    assert!(capabilities.rust_tests.available);
}

#[test]
fn a_vitest_that_cannot_load_its_config_marks_frontend_unavailable() {
    // KT-1266: `--version` passes while the config bundle cannot be written.
    let (_fx, _home, lane, provisioned) = ready_lane();
    let runner = ScriptedRunner::failing_on("--passWithNoTests");

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(!capabilities.frontend_tests.available);
    assert!(
        capabilities
            .frontend_tests
            .reason
            .contains("cannot load its config"),
        "{}",
        capabilities.frontend_tests.reason
    );
    assert!(capabilities.rust_tests.available);
}

#[test]
fn port_binding_needs_both_the_policy_and_a_working_bind() {
    let (_fx, _home, lane, provisioned) = ready_lane();
    let runner = ScriptedRunner::passing();

    let denied = smoke_check_with(&lane, &provisioned, false, &runner, &bind_ok);
    assert!(!denied.port_binding.available);
    assert!(denied.port_binding.reason.contains("policy"));

    let refused = smoke_check_with(&lane, &provisioned, true, &runner, &bind_refused);
    assert!(!refused.port_binding.available);
    assert!(refused
        .port_binding
        .reason
        .contains("binding 127.0.0.1 failed"));
}

#[test]
fn without_installed_frontend_deps_the_reason_says_no_network_install() {
    let fx = fixture();
    fx.with_project_files();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let provisioned = lane.provision(&caches_of(&home, &fx));
    let runner = ScriptedRunner::passing();

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(!capabilities.frontend_tests.available);
    assert!(capabilities
        .frontend_tests
        .reason
        .contains("never installs from the network"));
}

#[test]
fn a_project_without_cargo_or_frontend_reports_not_applicable() {
    let fx = fixture();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let provisioned = lane.provision(&caches_of(&home, &fx));
    let runner = ScriptedRunner::passing();

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(capabilities.rust_tests.reason.starts_with("not applicable"));
    assert!(capabilities
        .frontend_tests
        .reason
        .starts_with("not applicable"));
    assert!(runner.calls.lock().unwrap().is_empty());
}

/// KT-1747 — the probes follow the project's own toolchain roots, not Kronn's
/// layout. A root Node app (a front-end repository), a Cargo crate in a
/// sub-directory (a PHP project with a Rust helper).
#[test]
fn a_root_node_app_has_its_vitest_probed_where_it_lives() {
    let fx = fixture();
    std::fs::write(fx.worktree.join("package.json"), "{}").unwrap();
    std::fs::write(fx.worktree.join("yarn.lock"), "").unwrap();
    std::fs::write(fx.worktree.join("Makefile"), "test:\n\ttrue\n").unwrap();
    std::fs::create_dir_all(fx.worktree.join("application")).unwrap();
    std::fs::write(fx.worktree.join("application/composer.json"), "{}").unwrap();
    let bin = fx.repo.join("node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("vitest"), "#!/bin/sh\n").unwrap();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let provisioned = lane.provision(&caches_of(&home, &fx));
    let runner = ScriptedRunner::passing();

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(capabilities.frontend_tests.available, "{capabilities:?}");
    assert!(
        capabilities
            .frontend_tests
            .reason
            .contains("runs from node_modules"),
        "{}",
        capabilities.frontend_tests.reason
    );
    assert!(capabilities.rust_tests.is_not_applicable());
    let calls = runner.calls.lock().unwrap();
    assert_eq!(calls[0].cwd, fx.worktree);
}

#[test]
fn a_node_app_that_does_not_use_vitest_is_not_told_its_tests_are_unavailable() {
    let fx = fixture();
    std::fs::write(fx.worktree.join("package.json"), "{}").unwrap();
    let bin = fx.repo.join("node_modules/.bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("jest"), "#!/bin/sh\n").unwrap();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let provisioned = lane.provision(&caches_of(&home, &fx));
    let runner = ScriptedRunner::passing();

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(
        capabilities.frontend_tests.is_not_applicable(),
        "{capabilities:?}"
    );
    assert!(runner.calls.lock().unwrap().is_empty());
}

#[test]
fn a_cargo_crate_in_a_sub_directory_is_probed_in_its_own_directory() {
    let fx = fixture();
    std::fs::create_dir_all(fx.worktree.join("redis-flush")).unwrap();
    std::fs::write(fx.worktree.join("redis-flush/Cargo.toml"), "").unwrap();
    std::fs::create_dir_all(fx.worktree.join("tools/second")).unwrap();
    std::fs::write(fx.worktree.join("tools/second/Cargo.toml"), "").unwrap();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let provisioned = lane.provision(&caches_of(&home, &fx));
    let runner = ScriptedRunner::passing();

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(capabilities.rust_tests.available, "{capabilities:?}");
    let calls = runner.calls.lock().unwrap();
    let fetches: Vec<_> = calls
        .iter()
        .filter(|call| call.args.first().is_some_and(|arg| arg == "fetch"))
        .map(|call| call.cwd.clone())
        .collect();
    assert_eq!(
        fetches,
        [
            fx.worktree.join("redis-flush"),
            fx.worktree.join("tools/second")
        ]
    );
}

#[test]
fn an_unreachable_crate_among_several_names_itself() {
    let fx = fixture();
    std::fs::create_dir_all(fx.worktree.join("redis-flush")).unwrap();
    std::fs::write(fx.worktree.join("redis-flush/Cargo.toml"), "").unwrap();
    let home = fake_cargo_home(true);
    let lane = fx.lane();
    let provisioned = lane.provision(&caches_of(&home, &fx));
    let runner = ScriptedRunner::failing_on("fetch");

    let capabilities = smoke_check_with(&lane, &provisioned, true, &runner, &bind_ok);

    assert!(!capabilities.rust_tests.available);
    assert!(
        capabilities.rust_tests.reason.contains("redis-flush"),
        "{}",
        capabilities.rust_tests.reason
    );
}

#[test]
fn an_unpreparable_lane_is_unverified_not_an_error() {
    let scratch = tempfile::tempdir().unwrap();
    let missing = scratch.path().join("kronn-kt-1246-does-not-exist");
    let capabilities = check_worktree(&missing, true, &ScriptedRunner::passing());

    assert!(!capabilities.any_available());
    assert!(capabilities
        .rust_tests
        .reason
        .contains("could not be prepared"));
}

#[test]
fn the_capability_record_roundtrips_as_json() {
    let capabilities = ToolchainCapabilities {
        rust_tests: Capability::yes("ok"),
        frontend_tests: Capability::no("no deps"),
        port_binding: Capability::yes("bound"),
    };
    let json = serde_json::to_value(&capabilities).unwrap();
    assert_eq!(json["frontend_tests"]["available"], false);
    assert_eq!(json["frontend_tests"]["reason"], "no deps");
    let back: ToolchainCapabilities = serde_json::from_value(json).unwrap();
    assert_eq!(back, capabilities);
}

#[test]
#[serial_test::serial] // a real cargo finds its toolchain through HOME, which other tests move
fn the_process_runner_reports_success_failure_and_a_missing_program() {
    let dir = tempfile::tempdir().unwrap();
    let probe = |program: &str, args: &[&str]| ProbeCommand {
        program: program.into(),
        args: args.iter().map(|arg| arg.to_string()).collect(),
        cwd: dir.path().to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(10),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    };
    let runner = ProcessProbeRunner;

    let ok = runner.run(&probe("cargo", &["--version"]));
    assert!(ok.success, "{ok:?}");
    assert!(ok.detail.contains("cargo"), "{ok:?}");

    let failed = runner.run(&probe("cargo", &["definitely-not-a-subcommand"]));
    assert!(!failed.success);

    let missing = runner.run(&probe("kronn-no-such-program-kt-1246", &[]));
    assert!(!missing.success);
    assert!(missing.detail.contains("cannot start"), "{missing:?}");
}

/// KT-1736 — the warm-up's first build failed with a reason that was the last 300
/// bytes of cargo's output (`… -c aes-xts-enc.S warning: build failed`): the
/// compiler's own message, printed far above, was lost. The first error lines of
/// the output are kept beside the tail.
#[cfg(unix)] // runs a shell script through sh
#[test]
fn a_failed_probe_keeps_its_first_error_lines_beside_the_tail() {
    let dir = tempfile::tempdir().unwrap();
    let script = "echo 'warning: unused import: `std::error::Error`' >&2; \
                  echo 'warning: aws-lc-sys@0.44.0: clang: error: unable to make temporary file' >&2; \
                  i=0; while [ $i -lt 200 ]; do echo \"   Compiling filler-$i v0.1.0 with a long enough line\" >&2; i=$((i+1)); done; \
                  echo 'warning: build failed, waiting for other jobs to finish...' >&2; exit 101";
    let outcome = ProcessProbeRunner.run(&ProbeCommand {
        program: "sh".into(),
        args: vec!["-c".into(), script.into()],
        cwd: dir.path().to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(20),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    });
    assert!(!outcome.success, "{outcome:?}");
    assert!(outcome.detail.contains("101"), "{outcome:?}");
    assert!(
        outcome
            .detail
            .contains("clang: error: unable to make temporary file"),
        "the compiler's message is kept: {outcome:?}"
    );
    assert!(
        !outcome.detail.contains("unused import"),
        "a warning that merely names `error` is not an error line: {outcome:?}"
    );
    assert!(
        outcome.detail.contains("build failed"),
        "the tail is still there: {outcome:?}"
    );
}

#[test]
fn an_error_line_is_told_from_a_line_that_names_the_word() {
    for error in [
        "error: failed to run custom build command for `aws-lc-sys v0.44.0`",
        "error[E0432]: unresolved import",
        "warning: aws-lc-sys@0.44.0: clang: error: no such file",
        "fatal error: 'openssl/base.h' file not found",
        "  error occurred in cc-rs: command did not execute successfully",
        "thread 'main' panicked at build.rs:3:5:",
    ] {
        assert!(is_error_line(error), "{error}");
    }
    for fine in [
        "warning: unused import: `std::error::Error`",
        "   Compiling thiserror v2.0.0",
        "warning: failed to parse serde attribute",
    ] {
        assert!(!is_error_line(fine), "{fine}");
    }
}

#[test]
fn a_long_error_line_keeps_its_start_and_its_end() {
    let line = format!(
        "error occurred: \"cc\" {} \"-c\" \"aes-xts-enc.S\"",
        "-O0 ".repeat(400)
    );
    let clipped = clip_error_line(&line);
    assert!(
        clipped.chars().count() <= PROBE_ERROR_LINE_CHARS + 3,
        "{clipped}"
    );
    assert!(clipped.starts_with("error occurred"), "{clipped}");
    assert!(clipped.ends_with("\"-c\" \"aes-xts-enc.S\""), "{clipped}");
}

#[test]
fn the_failure_reason_does_not_repeat_what_the_tail_already_shows() {
    let first = vec!["error: boom".to_string(), "error: other".to_string()];
    assert_eq!(
        failure_detail(&first, "error: boom then the end"),
        "first errors: error: other | last output: error: boom then the end"
    );
    assert_eq!(failure_detail(&[], "just a tail"), "just a tail");
    assert_eq!(
        failure_detail(&["error: boom".to_string()], "error: boom"),
        "error: boom"
    );
}

/// KT-1718 — Claude Code caps a shell command at 10 minutes unless
/// `BASH_MAX_TIMEOUT_MS` says otherwise, and a cold test-profile build outlasts
/// that. Kronn sets both variables itself, the default never above the maximum.
#[test]
fn a_claude_task_worker_gets_the_shell_limits_of_the_settings() {
    assert_eq!(
        bash_timeout_env(900_000, 3_600_000),
        [
            ("BASH_DEFAULT_TIMEOUT_MS", "900000".to_string()),
            ("BASH_MAX_TIMEOUT_MS", "3600000".to_string()),
        ]
    );
    assert_eq!(
        bash_timeout_env(7_200_000, 3_600_000)[0].1,
        "3600000",
        "a default above the maximum is lowered to it"
    );

    // They win over what the backend was started with.
    let mut command = std::process::Command::new("true");
    command.env("BASH_MAX_TIMEOUT_MS", "1000");
    apply_bash_timeouts(&mut command);
    let env: std::collections::HashMap<_, _> = command
        .get_envs()
        .filter_map(|(name, value)| {
            Some((name.to_str()?.to_string(), value?.to_str()?.to_string()))
        })
        .collect();
    let default_ms: u64 = env["BASH_DEFAULT_TIMEOUT_MS"].parse().unwrap();
    let max_ms: u64 = env["BASH_MAX_TIMEOUT_MS"].parse().unwrap();
    assert!(max_ms > 600_000, "above Claude Code's own 10 minute cap");
    assert!(default_ms <= max_ms);
}

/// KT-1727 second review — a process a seed build left in the background is
/// ended with it, before Kronn checks what the build wrote.
#[cfg(unix)] // process groups and signals (libc::kill)
#[test]
fn a_session_ending_runner_ends_what_the_command_left_running() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!(
        "sleep 30 >/dev/null 2>&1 & echo $! > '{}'; exit 0",
        pid_file.display()
    );
    let outcome = SessionEndingProbeRunner.run(&ProbeCommand {
        program: "sh".into(),
        args: vec!["-c".into(), script],
        cwd: dir.path().to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(20),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    });
    assert!(outcome.success, "{outcome:?}");
    let pid: libc::pid_t = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only probes the pid.
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let survived = alive();
    if survived {
        // SAFETY: the pid is the `sleep` this test started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(!survived, "the background child outlived the command");
}

/// KT-2226 — a child that made a session of its own escapes the session ending
/// and keeps the probe's output pipes open. Waiting for their end held the lane
/// warm-up for hours with no process of its own left: the probe returns once its
/// own command exited, whatever still holds its pipes.
#[cfg(unix)] // setsid and signals (libc::kill)
#[test]
fn a_probe_returns_although_an_escaped_child_keeps_its_pipes_open() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    // The escaped child keeps the inherited stdout and stderr: no redirection.
    // The probe itself fails with an error line, which must reach its reason
    // although its pipes never end.
    let script = format!(
        "python3 -c 'import os,sys,time; os.setsid(); open(sys.argv[1], \"w\").write(str(os.getpid())); time.sleep(60)' '{0}' & \
         while [ ! -s '{0}' ]; do sleep 0.05; done; \
         echo 'error[E0425]: cannot find value `lane` in this scope' >&2; \
         echo 'warning: build failed, waiting for other jobs to finish' >&2; exit 3",
        pid_file.display()
    );
    let started = std::time::Instant::now();
    let outcome = SessionEndingProbeRunner.run(&ProbeCommand {
        program: "sh".into(),
        args: vec!["-c".into(), script],
        cwd: dir.path().to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(20),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    });
    let took = started.elapsed();
    if let Some(pid) = std::fs::read_to_string(&pid_file)
        .ok()
        .and_then(|pid| pid.trim().parse::<libc::pid_t>().ok())
    {
        // SAFETY: the pid is the python this test started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(
        took < PROBE_DRAIN_GRACE + Duration::from_secs(5),
        "the probe waited {took:?} for pipes an escaped child holds"
    );
    assert!(!outcome.success, "{outcome:?}");
    assert!(
        outcome.detail.starts_with("exited with")
            && outcome
                .detail
                .contains("error[E0425]: cannot find value `lane` in this scope")
            && outcome.detail.contains("waiting for other jobs to finish"),
        "the output read before the grace ended is kept: {}",
        outcome.detail
    );
}

/// KT-1727 third review — a child that moved to a process group of its own is
/// still a member of the build's session: it is ended too.
#[cfg(all(unix, any(target_os = "macos", target_os = "linux")))] // signals; sessions via libproc or /proc
#[test]
fn a_session_ending_runner_ends_a_child_that_left_the_process_group() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("pid");
    let script = format!(
        "python3 -c 'import os,sys,time; os.setpgid(0, 0); open(sys.argv[1], \"w\").write(str(os.getpid())); time.sleep(30)' '{0}' >/dev/null 2>&1 & \
         while [ ! -s '{0}' ]; do sleep 0.05; done; exit 0",
        pid_file.display()
    );
    let outcome = SessionEndingProbeRunner.run(&ProbeCommand {
        program: "sh".into(),
        args: vec!["-c".into(), script],
        cwd: dir.path().to_path_buf(),
        env: Vec::new(),
        timeout: Duration::from_secs(20),
        priority: crate::core::background_priority::Priority::Normal,
        clean_env: false,
    });
    assert!(outcome.success, "{outcome:?}");
    let pid: libc::pid_t = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // SAFETY: signal 0 only probes the pid.
    let alive = || unsafe { libc::kill(pid, 0) } == 0;
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while alive() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    let survived = alive();
    if survived {
        // SAFETY: the pid is the python this test started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(
        !survived,
        "a child in another process group outlived the command"
    );
}

// ── KT-2131 ──────────────────────────────────────────────────────────────

/// The worker links its `frontend/` to another project of the user's: the
/// layer (its links, its marker) is never made there.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_frontend_directory_linked_out_by_the_worker_is_never_layered() {
    let fx = fixture();
    fx.with_project_files();
    fx.with_main_node_modules();
    let victim = fx.repo.join("other-project");
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::write(victim.join("package.json"), "{}").unwrap();
    std::fs::remove_dir_all(fx.worktree.join("frontend")).unwrap();
    std::os::unix::fs::symlink(&victim, fx.worktree.join("frontend")).unwrap();
    let home = fake_cargo_home(true);

    let provisioned = fx.lane().provision(&caches_of(&home, &fx));

    assert!(
        matches!(provisioned.frontend_deps, FrontendDeps::Failed(_)),
        "{:?}",
        provisioned.frontend_deps
    );
    assert!(std::fs::symlink_metadata(victim.join("node_modules")).is_err());
}

/// The worker swaps the lane's Cargo home for a link to a directory of the
/// user's: Kronn links nothing into it.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_cargo_home_linked_out_by_the_worker_gets_no_link() {
    let fx = fixture();
    fx.with_project_files();
    let lane = fx.lane();
    let victim = fx.repo.join("dot-cargo");
    std::fs::create_dir_all(&victim).unwrap();
    std::fs::create_dir_all(&lane.cargo_target_dir).unwrap();
    std::os::unix::fs::symlink(&victim, &lane.cargo_home).unwrap();
    let home = fake_cargo_home(true);

    let provisioned = lane.provision(&caches_of(&home, &fx));

    assert!(!provisioned.cargo_home_ready);
    assert_eq!(std::fs::read_dir(&victim).unwrap().count(), 0);
}
