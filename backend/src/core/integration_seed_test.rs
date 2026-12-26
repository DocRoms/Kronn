use super::*;
use crate::core::task_worker_env::{ProbeOutcome, WorkerLane};
use crate::core::task_worker_sandbox::{real_path, seatbelt_literal};
use std::sync::Mutex;

fn git(dir: &Path, args: &[&str]) -> String {
    let output = crate::core::cmd::git_cmd()
        .args([
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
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

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A repository on `integ` with a Rust root in `backend/`.
fn repo() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().canonicalize().unwrap().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "integ"]);
    write(
        &repo.join("backend/Cargo.toml"),
        "[package]\nname = \"b\"\n",
    );
    write(&repo.join("backend/src/lib.rs"), "pub fn b() {}\n");
    write(&repo.join("README.md"), "readme\n");
    // As in a real repository: the seeds live under an ignored `target/`.
    write(&repo.join(".gitignore"), "/target\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "one"]);
    (tmp, repo)
}

fn commit_change(repo: &Path, file: &str, text: &str) -> String {
    write(&repo.join(file), text);
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-qm", "change"]);
    git(repo, &["rev-parse", "HEAD"])
}

#[test]
fn seed_git_uses_git_path_spelling_for_the_checkout_and_private_index() {
    let (_tmp, repo) = repo();
    let layout = SeedLayout::at(PathBuf::from(r"\\?\C:\seed space"));
    let cmd = seed_git(&repo, r"\\?\UNC\server\share\repo.git", &layout).unwrap();
    let plain = SeedLayout::at(PathBuf::from(r"C:\seed space"));
    assert_eq!(cmd.get_current_dir(), Some(layout.root.as_path()));
    let args: Vec<_> = cmd.get_args().collect();
    let tree = format!("--work-tree={}", plain.checkout.display());
    assert!(
        args.ends_with(&[r"--git-dir=\\server\share\repo.git".as_ref(), tree.as_ref()]),
        "{args:?}"
    );
    let index = cmd
        .get_envs()
        .find(|(key, _)| *key == "GIT_INDEX_FILE")
        .unwrap()
        .1;
    assert_eq!(index, Some(plain.root.join(INDEX_FILE).as_os_str()));
}

type OnBuild = Box<dyn Fn(&ProbeCommand) + Send + Sync>;

/// Records the commands; succeeds or fails the builds; writes a `debug/` like Cargo.
struct Builds {
    ok: bool,
    calls: Mutex<Vec<ProbeCommand>>,
    on_build: Option<OnBuild>,
}

impl Builds {
    fn new(ok: bool) -> Arc<Self> {
        Arc::new(Self {
            ok,
            calls: Mutex::new(Vec::new()),
            on_build: None,
        })
    }

    fn doing(on_build: impl Fn(&ProbeCommand) + Send + Sync + 'static) -> Arc<Self> {
        Arc::new(Self {
            ok: true,
            calls: Mutex::new(Vec::new()),
            on_build: Some(Box::new(on_build)),
        })
    }

    fn calls(&self) -> Vec<ProbeCommand> {
        self.calls.lock().unwrap().clone()
    }

    /// The cargo builds (confined ones included), by their cargo arguments.
    fn builds(&self) -> Vec<Vec<String>> {
        self.calls()
            .iter()
            .map(cargo_args)
            .filter(|args| args.first().is_some_and(|arg| arg != "fetch"))
            .collect()
    }
}

/// The arguments given to cargo, whether the command runs it or a sandbox does.
fn target_of(probe: &ProbeCommand) -> PathBuf {
    probe
        .env
        .iter()
        .find(|(name, _)| name == "CARGO_TARGET_DIR")
        .map(|(_, value)| PathBuf::from(value))
        .unwrap()
}

fn cargo_args(probe: &ProbeCommand) -> Vec<String> {
    if probe.program == "cargo" {
        return probe.args.clone();
    }
    let at = probe.args.iter().position(|arg| arg == "cargo").unwrap();
    probe.args[at + 1..].to_vec()
}

impl ProbeRunner for Builds {
    fn run(&self, probe: &ProbeCommand) -> ProbeOutcome {
        self.calls.lock().unwrap().push(probe.clone());
        let fetch = cargo_args(probe).first().is_some_and(|arg| arg == "fetch");
        if !fetch {
            if let Some((_, target)) = probe
                .env
                .iter()
                .find(|(name, _)| name == "CARGO_TARGET_DIR")
            {
                std::fs::create_dir_all(Path::new(target).join("debug/.fingerprint")).unwrap();
            }
            if let Some(on_build) = &self.on_build {
                on_build(probe);
            }
        }
        ProbeOutcome {
            success: self.ok || fetch,
            detail: if self.ok {
                String::new()
            } else {
                "error[E0425]: boom".into()
            },
        }
    }
}

/// A host whose sandbox is Seatbelt (the commands are only recorded).
fn sandboxed(builds: &Arc<Builds>) -> SeedRunner {
    SeedRunner {
        mechanism: Arc::new(|| Ok(Mechanism::Seatbelt)),
        inner: builds.clone(),
    }
}

fn plan() -> Vec<PlannedBuild> {
    vec![PlannedBuild {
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
    }]
}

fn env() -> Vec<(String, String)> {
    vec![(
        "CFLAGS_aarch64_apple_darwin".into(),
        "-save-temps=obj".into(),
    )]
}

fn inputs(builds: &[PlannedBuild]) -> SeedInputs {
    SeedInputs {
        builds: builds.to_vec(),
        compiler_env: env(),
        build_env: vec![("CARGO_NET_OFFLINE".into(), "true".into())],
        bootstrap: None,
    }
}

fn request<'a>(
    repo: &'a Path,
    inputs: &'a dyn Fn(&Path) -> Option<SeedInputs>,
    lock_wait: Duration,
    fetch: Option<SeedFetch>,
) -> RefreshRequest<'a> {
    RefreshRequest {
        repo,
        branch: "integ",
        inputs,
        timeout: Duration::from_secs(60),
        lock_wait,
        fetch,
    }
}

fn refresh_with(repo: &Path, builds: &[PlannedBuild], runner: &Arc<Builds>) -> SeedRefresh {
    let given = inputs(builds);
    refresh(
        &request(repo, &|_| Some(given.clone()), BRIEF_LOCK_WAIT, None),
        &sandboxed(runner),
        &CancellationToken::new(),
    )
}

#[test]
fn the_seed_is_built_at_the_branch_tip_with_the_lane_commands() {
    let (_tmp, repo) = repo();
    let tip = git(&repo, &["rev-parse", "HEAD"]);
    let runner = Builds::new(true);

    let outcome = refresh_with(&repo, &plan(), &runner);

    assert!(
        matches!(&outcome, SeedRefresh::Built { commit, rebuilt: true, .. } if *commit == tip),
        "{outcome:?}"
    );
    let layout = SeedLayout::of(&repo, "integ");
    assert_eq!(
        std::fs::read_to_string(layout.checkout.join("backend/src/lib.rs")).unwrap(),
        "pub fn b() {}\n"
    );
    let calls = runner.calls();
    let build = calls
        .iter()
        .find(|call| cargo_args(call)[0] == "test")
        .unwrap();
    assert_eq!(cargo_args(build), plan()[0].args);
    assert_eq!(build.cwd, layout.checkout);
    // Built in a fresh directory of the seed root, then kept as its target.
    let built_in = target_of(build);
    assert_eq!(built_in.file_name().unwrap(), "target");
    let work = built_in.parent().unwrap();
    assert_eq!(work.parent().unwrap(), layout.root);
    assert!(work
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with(BUILD_PREFIX));
    assert!(
        !work.exists(),
        "the build directory does not outlive the refresh"
    );
    assert!(layout.target.join("debug/.fingerprint").is_dir());

    let key = seed_key(&plan(), &env());
    assert!(usable(&repo, "integ", &tip, &key).is_ok());
    // Built already: a second refresh at the same tip builds nothing.
    write(&layout.root.join("tmp/left.o"), "");
    let again = refresh_with(&repo, &plan(), &Builds::new(true));
    assert!(
        !layout.root.join("tmp").exists(),
        "the builds' temp dir is emptied"
    );
    assert!(
        matches!(again, SeedRefresh::Built { rebuilt: false, .. }),
        "{again:?}"
    );
}

#[test]
fn a_seed_of_another_commit_or_for_other_commands_is_never_used() {
    let (_tmp, repo) = repo();
    let first = git(&repo, &["rev-parse", "HEAD"]);
    refresh_with(&repo, &plan(), &Builds::new(true));
    let key = seed_key(&plan(), &env());

    // The lane is not at the seed's commit.
    assert!(usable(&repo, "integ", "0123456789abcdef", &key).is_err());
    // Other commands or another compiler environment.
    assert!(usable(&repo, "integ", &first, &seed_key(&plan(), &[])).is_err());
    // The branch moved: the seed is no longer at its tip, even for a lane at the old commit.
    let second = commit_change(&repo, "README.md", "changed\n");
    let why = usable(&repo, "integ", &first, &key).unwrap_err();
    assert!(why.contains("integ is at"), "{why}");
    assert!(usable(&repo, "integ", &second, &key).is_err());
}

#[test]
fn a_refresh_rewrites_only_the_files_that_changed() {
    let (_tmp, repo) = repo();
    refresh_with(&repo, &plan(), &Builds::new(true));
    let layout = SeedLayout::of(&repo, "integ");
    let lib = layout.checkout.join("backend/src/lib.rs");
    let readme = layout.checkout.join("README.md");
    let before = |path: &Path| std::fs::metadata(path).unwrap().modified().unwrap();
    let (lib_before, readme_before) = (before(&lib), before(&readme));
    // A rewrite would show as a later mtime.
    std::thread::sleep(Duration::from_millis(50));

    let second = commit_change(&repo, "README.md", "changed\n");
    refresh_with(&repo, &plan(), &Builds::new(true));

    assert_eq!(before(&lib), lib_before, "unchanged: untouched");
    assert_eq!(std::fs::read_to_string(&readme).unwrap(), "changed\n");
    assert!(before(&readme) > readme_before);
    assert!(usable(&repo, "integ", &second, &seed_key(&plan(), &env())).is_ok());
}

#[test]
fn a_failed_build_leaves_no_usable_seed() {
    let (_tmp, repo) = repo();
    let tip = git(&repo, &["rev-parse", "HEAD"]);

    let outcome = refresh_with(&repo, &plan(), &Builds::new(false));

    assert!(
        matches!(&outcome, SeedRefresh::Failed { reason } if reason.contains("E0425")),
        "{outcome:?}"
    );
    assert!(usable(&repo, "integ", &tip, &seed_key(&plan(), &env())).is_err());
    assert!(
        !SeedLayout::of(&repo, "integ").target.exists(),
        "what a refused build wrote is wiped"
    );
}

#[test]
fn no_planned_build_means_no_seed() {
    let (_tmp, repo) = repo();
    let runner = Builds::new(true);
    let outcome = refresh_with(&repo, &[], &runner);
    assert!(matches!(outcome, SeedRefresh::Failed { .. }));
    assert!(runner.calls().is_empty());
    assert!(!SeedLayout::of(&repo, "integ").state_path().exists());
}

#[test]
fn the_seed_is_outside_every_lane_write_root() {
    let (_tmp, repo) = repo();
    let layout = SeedLayout::of(&repo, "integ/0.15.4-workers");
    for name in ["task-kt-1-aaaa", "task-kronn-seed", "task-integ"] {
        let worktree = repo.join(".kronn/worktrees").join(name);
        let lane = WorkerLane::for_worktree(&worktree).unwrap();
        for root in lane.write_roots() {
            assert!(
                !layout.root.starts_with(&root),
                "{} is under {}",
                layout.root.display(),
                root.display()
            );
            assert!(!root.starts_with(&layout.root));
        }
    }
    assert!(layout.root.starts_with(repo.join("target").join(SEEDS_DIR)));
    // Two branches that sanitize alike keep apart.
    assert_ne!(
        SeedLayout::of(&repo, "a/b").root,
        SeedLayout::of(&repo, "a_b").root
    );
}

#[test]
fn tracked_files_are_listed_only_for_a_clean_worktree_at_the_commit() {
    let (_tmp, repo) = repo();
    let head = git(&repo, &["rev-parse", "HEAD"]);

    let files = clean_tracked_files(&repo, &head).unwrap();
    assert!(files.contains(&PathBuf::from("backend/src/lib.rs")));
    assert_eq!(clean_tracked_files(&repo, "0123456789abcdef"), None);

    write(&repo.join("README.md"), "edited\n");
    assert_eq!(
        clean_tracked_files(&repo, &head),
        None,
        "a modified file must keep its mtime"
    );
}

// ─── KT-1727 review: integrated code is not trusted ──────────────────────────

#[test]
fn a_host_with_no_sandbox_builds_no_seed() {
    let (_tmp, repo) = repo();
    let builds = Builds::new(true);
    let runner = SeedRunner {
        mechanism: Arc::new(|| Err("no sandbox-exec".to_string())),
        inner: builds.clone(),
    };
    let given = inputs(&plan());

    let outcome = refresh(
        &request(&repo, &|_| Some(given.clone()), BRIEF_LOCK_WAIT, None),
        &runner,
        &CancellationToken::new(),
    );

    assert!(
        matches!(&outcome, SeedRefresh::Failed { reason } if reason.contains("no sandbox")),
        "{outcome:?}"
    );
    assert!(builds.calls().is_empty(), "nothing ran");
    assert!(!SeedLayout::of(&repo, "integ").root.exists());
}

#[test]
fn every_seed_build_runs_confined_to_a_fresh_build_directory_alone() {
    let (_tmp, repo) = repo();
    let builds = Builds::new(true);

    refresh_with(&repo, &plan(), &builds);

    let layout = SeedLayout::of(&repo, "integ");
    let calls = builds.calls();
    let build = calls
        .iter()
        .find(|call| cargo_args(call)[0] == "test")
        .unwrap();
    assert_eq!(build.program, Mechanism::Seatbelt.launcher());
    let profile = &build.args[1];
    let work = target_of(build).parent().unwrap().to_path_buf();
    assert!(
        profile.contains(&seatbelt_literal(&work).unwrap()),
        "the build directory is writable"
    );
    // A second refresh builds in another directory: what the first left cannot follow.
    commit_change(&repo, "README.md", "changed\n");
    let again = Builds::new(true);
    refresh_with(&repo, &plan(), &again);
    let second = target_of(&again.calls()[0]).parent().unwrap().to_path_buf();
    assert_ne!(second, work);
    assert!(!again.calls()[0].args[1].contains(&seatbelt_literal(&work).unwrap()));
    for kept in [
        layout.target.clone(),
        layout.checkout.clone(),
        layout.root.clone(),
        layout.state_path(),
        repo.clone(),
    ] {
        assert!(
            !profile.contains(&seatbelt_literal(&real_path(&kept)).unwrap()),
            "{} is not writable",
            kept.display()
        );
    }
    assert!(!profile.contains("(allow network-outbound"), "no network");
}

#[test]
fn the_dependencies_are_fetched_by_lock_before_the_confined_builds() {
    let (_tmp, repo) = repo();
    commit_change(&repo, "backend/Cargo.lock", "version = 4\n");
    let builds = Builds::new(true);
    let asked: Arc<Mutex<Vec<(PathBuf, PathBuf, usize)>>> = Arc::default();
    let fetch: SeedFetch = {
        let (asked, builds) = (asked.clone(), builds.clone());
        Arc::new(move |checkout, lock_dir, _runner, _cancel| {
            let built = builds.builds().len();
            asked
                .lock()
                .unwrap()
                .push((checkout.to_path_buf(), lock_dir.to_path_buf(), built));
        })
    };
    let given = inputs(&plan());

    refresh(
        &request(
            &repo,
            &|_| Some(given.clone()),
            BRIEF_LOCK_WAIT,
            Some(fetch),
        ),
        &sandboxed(&builds),
        &CancellationToken::new(),
    );

    let layout = SeedLayout::of(&repo, "integ");
    assert_eq!(
        *asked.lock().unwrap(),
        vec![(layout.checkout.clone(), layout.checkout.join("backend"), 0)],
        "once per lock, before any build"
    );
    assert_eq!(builds.builds().len(), 1);
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_tip_with_a_symlink_out_of_its_checkout_is_never_built() {
    let (tmp, repo) = repo();
    let outside = tmp.path().join("elsewhere.rs");
    write(&outside, "fn main() {}\n");
    std::os::unix::fs::symlink(&outside, repo.join("backend/build.rs")).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "link"]);
    let builds = Builds::new(true);

    let outcome = refresh_with(&repo, &plan(), &builds);

    assert!(
        matches!(&outcome, SeedRefresh::Failed { reason }
            if reason.contains("symlinks") && reason.contains("backend/build.rs")),
        "{outcome:?}"
    );
    assert!(builds.builds().is_empty(), "nothing built");
    // A link that stays inside is fine.
    std::fs::remove_file(repo.join("backend/build.rs")).unwrap();
    std::os::unix::fs::symlink("src/lib.rs", repo.join("backend/build.rs")).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "inside"]);
    let inside = refresh_with(&repo, &plan(), &Builds::new(true));
    assert!(matches!(inside, SeedRefresh::Built { .. }), "{inside:?}");
}

#[test]
fn a_build_that_rewrites_a_tracked_file_leaves_no_seed_and_the_next_checkout_restores_it() {
    let (_tmp, repo) = repo();
    let layout = SeedLayout::of(&repo, "integ");
    let lib = layout.checkout.join("backend/src/lib.rs");
    let rewritten = lib.clone();
    let planted = layout.checkout.join("backend/src/planted.rs");
    let plant = planted.clone();
    let builds = Builds::doing(move |_| {
        std::fs::write(&rewritten, "pub fn b() { 1; }\n").unwrap();
        std::fs::write(&plant, "pub fn planted() {}\n").unwrap();
    });

    let outcome = refresh_with(&repo, &plan(), &builds);

    assert!(
        matches!(&outcome, SeedRefresh::Failed { reason } if reason.contains("backend/src/lib.rs")),
        "{outcome:?}"
    );
    let tip = git(&repo, &["rev-parse", "HEAD"]);
    assert!(usable(&repo, "integ", &tip, &seed_key(&plan(), &env())).is_err());
    // The next tip leaves lib.rs alone: the checkout must still be the commit's.
    let second = commit_change(&repo, "README.md", "changed\n");
    let again = refresh_with(&repo, &plan(), &Builds::new(true));
    assert!(matches!(again, SeedRefresh::Built { .. }), "{again:?}");
    assert_eq!(std::fs::read_to_string(&lib).unwrap(), "pub fn b() {}\n");
    assert!(!planted.exists(), "what a build left in the checkout goes");
    assert!(usable(&repo, "integ", &second, &seed_key(&plan(), &env())).is_ok());
}

#[test]
fn a_failed_seed_build_is_not_retried_at_the_same_commit() {
    let (_tmp, repo) = repo();
    refresh_with(&repo, &plan(), &Builds::new(false));
    let retry = Builds::new(true);

    let outcome = refresh_with(&repo, &plan(), &retry);

    assert!(
        matches!(&outcome, SeedRefresh::Failed { reason } if reason.contains("already failed")),
        "{outcome:?}"
    );
    assert!(retry.builds().is_empty(), "not built again");
    // A new commit is tried.
    commit_change(&repo, "README.md", "changed\n");
    let next = Builds::new(true);
    assert!(matches!(
        refresh_with(&repo, &plan(), &next),
        SeedRefresh::Built { .. }
    ));
    assert_eq!(next.builds().len(), 1);
}

/// The seed's lock, held as another process's refresh holds it.
fn hold(layout: &SeedLayout) -> std::fs::File {
    std::fs::create_dir_all(&layout.root).unwrap();
    let file = lock_file(layout).unwrap();
    FileExt::try_lock_exclusive(&file).unwrap();
    file
}

#[test]
fn a_held_seed_is_waited_for_only_as_long_as_asked_and_never_past_a_cancel() {
    let (_tmp, repo) = repo();
    let layout = SeedLayout::of(&repo, "integ");
    let held = hold(&layout);

    let started = Instant::now();
    let busy = refresh_with(&repo, &plan(), &Builds::new(true));
    assert!(
        matches!(&busy, SeedRefresh::Failed { reason } if reason.contains("another refresh")),
        "{busy:?}"
    );
    assert!(lock_shared(
        &layout,
        Duration::from_millis(200),
        &CancellationToken::new()
    )
    .unwrap()
    .is_none());
    let cancel = CancellationToken::new();
    cancel.cancel();
    assert!(lock_shared(&layout, Duration::from_secs(600), &cancel)
        .unwrap()
        .is_none());
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    drop(held);
    assert!(
        lock_shared(&layout, BRIEF_LOCK_WAIT, &CancellationToken::new())
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_refresh_that_waited_builds_the_tip_of_when_it_got_the_lock() {
    let (_tmp, repo) = repo();
    let layout = SeedLayout::of(&repo, "integ");
    let held = hold(&layout);
    let waiting = {
        let repo = repo.clone();
        std::thread::spawn(move || {
            let given = inputs(&plan());
            refresh(
                &request(
                    &repo,
                    &|_| Some(given.clone()),
                    Duration::from_secs(30),
                    None,
                ),
                &sandboxed(&Builds::new(true)),
                &CancellationToken::new(),
            )
        })
    };
    std::thread::sleep(Duration::from_millis(300));
    let newer = commit_change(&repo, "README.md", "newer\n");
    drop(held);

    let outcome = waiting.join().unwrap();

    assert!(
        matches!(&outcome, SeedRefresh::Built { commit, .. } if *commit == newer),
        "{outcome:?}"
    );
}

#[test]
fn the_seed_inputs_are_read_from_the_tip_checkout() {
    let (_tmp, repo) = repo();
    let seen: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    let read = |checkout: &Path| {
        seen.lock().unwrap().push(checkout.to_path_buf());
        assert!(
            checkout.join("backend/Cargo.toml").is_file(),
            "the tip is checked out"
        );
        Some(inputs(&plan()))
    };
    refresh(
        &request(&repo, &read, BRIEF_LOCK_WAIT, None),
        &sandboxed(&Builds::new(true)),
        &CancellationToken::new(),
    );
    assert_eq!(
        *seen.lock().unwrap(),
        vec![SeedLayout::of(&repo, "integ").checkout]
    );
}

#[cfg(unix)] // Windows has no build copies: clone_tree is Unix-only and the open lock prevents renaming
#[test]
fn seeds_of_gone_branches_are_pruned_and_live_ones_kept() {
    let (_tmp, repo) = repo();
    git(&repo, &["branch", "release-old"]);
    let refresh_branch = |branch: &str| {
        let given = inputs(&plan());
        refresh(
            &RefreshRequest {
                branch,
                ..request(&repo, &|_| Some(given.clone()), BRIEF_LOCK_WAIT, None)
            },
            &sandboxed(&Builds::new(true)),
            &CancellationToken::new(),
        )
    };
    assert!(matches!(refresh_branch("integ"), SeedRefresh::Built { .. }));
    assert!(matches!(
        refresh_branch("release-old"),
        SeedRefresh::Built { .. }
    ));
    let (live, old) = (
        SeedLayout::of(&repo, "integ"),
        SeedLayout::of(&repo, "release-old"),
    );
    assert!(seed_dirs(&repo).iter().all(|dir| !dir.gone));
    git(&repo, &["branch", "-D", "release-old"]);

    // In use: kept, and a per-entry removal says so.
    let held = hold(&old);
    assert!(prune_gone(&repo).is_empty());
    assert!(remove_gone(&repo, &old.root).unwrap_err().contains("holds"));
    drop(held);

    assert_eq!(prune_gone(&repo), vec![old.root.clone()]);
    assert!(!old.root.exists());
    assert!(live.root.exists());
    assert!(remove_gone(&repo, &live.root).unwrap_err().contains("live"));
}

// ─── KT-1727 second review ───────────────────────────────────────────────────

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_tip_with_a_link_out_of_its_checkout_is_never_read() {
    let (tmp, repo) = repo();
    let outside = tmp.path().join("secret");
    write(&outside, "[package]\n");
    std::os::unix::fs::symlink(&outside, repo.join("backend/Cargo.lock")).unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-qm", "link"]);
    let read = std::sync::atomic::AtomicUsize::new(0);
    let given = inputs(&plan());
    let inputs = |_: &Path| {
        read.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Some(given.clone())
    };

    let outcome = refresh(
        &request(&repo, &inputs, BRIEF_LOCK_WAIT, None),
        &sandboxed(&Builds::new(true)),
        &CancellationToken::new(),
    );

    assert!(
        matches!(&outcome, SeedRefresh::Failed { reason } if reason.contains("symlinks")),
        "{outcome:?}"
    );
    assert_eq!(
        read.load(std::sync::atomic::Ordering::SeqCst),
        0,
        "the tree is not read"
    );
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_build_that_leaves_a_symlink_in_the_seed_target_leaves_no_target() {
    let (tmp, repo) = repo();
    let outside = tmp.path().join("projects");
    std::fs::create_dir_all(&outside).unwrap();
    let layout = SeedLayout::of(&repo, "integ");
    let builds = Builds::doing(move |probe| {
        let fingerprints = target_of(probe).join("debug/.fingerprint");
        std::fs::remove_dir_all(&fingerprints).unwrap();
        std::os::unix::fs::symlink(&outside, &fingerprints).unwrap();
    });

    let outcome = refresh_with(&repo, &plan(), &builds);

    assert!(
        matches!(&outcome, SeedRefresh::Failed { reason } if reason.contains("symlink")),
        "{outcome:?}"
    );
    assert!(!layout.target.exists(), "the target is wiped");
    assert!(
        tmp.path().join("projects").is_dir(),
        "nothing outside is touched"
    );
}

#[cfg(target_os = "macos")] // symlinks; macOS Seatbelt sandbox-exec
#[test]
fn a_bootstrap_target_holding_a_symlink_is_not_taken() {
    let (tmp, repo) = repo();
    let main_target = tmp.path().join("main-target");
    let debug = main_target.join("debug");
    std::fs::create_dir_all(debug.join(".fingerprint/dep-1111aaaa")).unwrap();
    std::fs::create_dir_all(debug.join("deps")).unwrap();
    std::fs::write(debug.join(crate::core::seed_prune::CARGO_BUILD_LOCK), "").unwrap();
    let elsewhere = tmp.path().join("elsewhere");
    std::fs::create_dir_all(&elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, debug.join("deps/out")).unwrap();
    let given = SeedInputs {
        bootstrap: Some((main_target, repo.clone())),
        ..inputs(&plan())
    };

    let outcome = refresh(
        &request(&repo, &|_| Some(given.clone()), BRIEF_LOCK_WAIT, None),
        &sandboxed(&Builds::new(true)),
        &CancellationToken::new(),
    );

    assert!(matches!(outcome, SeedRefresh::Built { .. }), "{outcome:?}");
    let layout = SeedLayout::of(&repo, "integ");
    assert!(!layout.target.join("debug/deps/out").exists());
    assert!(!layout
        .target
        .join("debug/.fingerprint/dep-1111aaaa")
        .exists());
}

#[test]
fn a_build_outside_target_debug_is_not_seeded() {
    let (_tmp, repo) = repo();
    for extra in [
        &["--release"][..],
        &["--profile", "bench"],
        &["--target=x86_64-unknown-linux-gnu"],
        &["--target-dir", "elsewhere"],
    ] {
        let mut builds = plan();
        builds[0]
            .args
            .extend(extra.iter().map(|arg| arg.to_string()));
        let runner = Builds::new(true);

        let outcome = refresh_with(&repo, &builds, &runner);

        assert!(
            matches!(&outcome, SeedRefresh::Failed { reason } if reason.contains("target/debug")),
            "{extra:?}: {outcome:?}"
        );
        assert!(runner.builds().is_empty(), "{extra:?}");
    }
    let mut test_profile = plan();
    test_profile[0]
        .args
        .extend(["--profile".into(), "test".into()]);
    assert!(matches!(
        refresh_with(&repo, &test_profile, &Builds::new(true)),
        SeedRefresh::Built { .. }
    ));
}

#[test]
fn a_filter_the_tip_selects_never_runs_in_the_seed_checkout() {
    let (tmp, repo) = repo();
    let ran = tmp.path().join("filter-ran");
    git(
        &repo,
        &[
            "config",
            "filter.owner.smudge",
            &format!("touch {} && cat", ran.display()),
        ],
    );
    commit_change(&repo, ".gitattributes", "*.rs filter=owner\n");

    let outcome = refresh_with(&repo, &plan(), &Builds::new(true));

    assert!(matches!(outcome, SeedRefresh::Built { .. }), "{outcome:?}");
    assert!(!ran.exists(), "the smudge filter ran");
    assert_eq!(
        std::fs::read_to_string(
            SeedLayout::of(&repo, "integ")
                .checkout
                .join("backend/src/lib.rs")
        )
        .unwrap(),
        "pub fn b() {}\n"
    );
}

#[cfg(unix)] // Windows has no build copies: clone_tree is Unix-only and the open lock prevents renaming
#[test]
fn a_lock_waited_on_while_the_seed_was_removed_is_not_taken() {
    let (_tmp, repo) = repo();
    let layout = SeedLayout::of(&repo, "integ");
    let held = hold(&layout);
    let waiting = {
        let layout = layout.clone();
        std::thread::spawn(move || {
            lock_shared(&layout, Duration::from_secs(10), &CancellationToken::new())
                .map(|lock| lock.is_some())
        })
    };
    std::thread::sleep(Duration::from_millis(300));
    std::fs::rename(&layout.root, removing_path(&layout.root)).unwrap();
    drop(held);

    assert!(
        !waiting.join().unwrap().unwrap_or(false),
        "the lock of a removed seed"
    );
}

// ─── KT-1727 third review: live swaps ────────────────────────────────────────

/// A process an earlier build left behind, as Seatbelt lets it act: it removes a
/// path of its write root and puts a link to `victim` in its place.
#[cfg(unix)]
fn survivor_swaps(path: &Path, victim: &Path) {
    let status = std::process::Command::new("sh")
        .args(["-c", "rm -rf \"$1\" && ln -s \"$2\" \"$1\"", "sh"])
        .arg(path)
        .arg(victim)
        .status()
        .unwrap();
    assert!(status.success());
}

/// A directory of the user's: a target with a link in it, as many have.
#[cfg(unix)]
fn victim(tmp: &Path) -> PathBuf {
    let victim = tmp.join("victim");
    write(&victim.join("target/debug/keep.txt"), "mine");
    write(&victim.join("tmp/keep.txt"), "mine");
    std::os::unix::fs::symlink(tmp, victim.join("target/debug/up")).unwrap();
    victim
}

#[cfg(unix)]
fn victim_intact(victim: &Path) -> bool {
    victim.join("target/debug/keep.txt").is_file()
        && victim.join("tmp/keep.txt").is_file()
        && victim.join("target/debug/up").symlink_metadata().is_ok()
}

/// The write root an earlier refresh's builds had, swapped while the next one
/// bootstraps: the next refresh never builds, bootstraps nor removes through it.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_write_root_an_earlier_build_had_is_never_followed_by_the_next_refresh() {
    let (tmp, repo) = repo();
    let victim = victim(tmp.path());
    let failing = Builds::new(false);
    refresh_with(&repo, &plan(), &failing);
    let earlier = target_of(&failing.calls()[0])
        .parent()
        .unwrap()
        .to_path_buf();
    commit_change(&repo, "README.md", "changed\n");
    let main_target = tmp.path().join("main-target");
    std::fs::create_dir_all(main_target.join("debug/.fingerprint/dep-1111aaaa")).unwrap();
    std::fs::create_dir_all(main_target.join("debug/deps")).unwrap();
    std::fs::write(
        main_target
            .join("debug")
            .join(crate::core::seed_prune::CARGO_BUILD_LOCK),
        "",
    )
    .unwrap();
    let given = SeedInputs {
        bootstrap: Some((main_target, repo.clone())),
        ..inputs(&plan())
    };
    let (swap_at, swap_to) = (earlier.clone(), victim.clone());
    test_hook::set("seed-bootstrap-cloned", move || {
        survivor_swaps(&swap_at, &swap_to)
    });

    let outcome = refresh(
        &request(&repo, &|_| Some(given.clone()), BRIEF_LOCK_WAIT, None),
        &sandboxed(&Builds::new(true)),
        &CancellationToken::new(),
    );
    test_hook::clear();

    assert!(matches!(outcome, SeedRefresh::Built { .. }), "{outcome:?}");
    assert!(victim_intact(&victim), "the victim survives");
    // The next refresh sweeps the planted link, never what it leads to.
    commit_change(&repo, "README.md", "again\n");
    refresh_with(&repo, &plan(), &Builds::new(true));
    assert!(earlier.symlink_metadata().is_err(), "the link is swept");
    assert!(victim_intact(&victim), "the victim survives the sweep");
}

/// The build directory swapped for a link once the builds end: refused, and
/// nothing is removed through the link.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_build_directory_swapped_for_a_link_after_the_builds_is_refused_untouched() {
    let (tmp, repo) = repo();
    let victim = victim(tmp.path());
    let builds = Builds::new(true);
    let (seen, swap_to) = (builds.clone(), victim.clone());
    test_hook::set("seed-builds-ended", move || {
        let work = target_of(&seen.calls()[0]).parent().unwrap().to_path_buf();
        survivor_swaps(&work, &swap_to);
    });

    let outcome = refresh_with(&repo, &plan(), &builds);
    test_hook::clear();

    assert!(
        matches!(&outcome, SeedRefresh::Failed { reason } if reason.contains("link")),
        "{outcome:?}"
    );
    assert!(victim_intact(&victim), "the victim survives");
    let layout = SeedLayout::of(&repo, "integ");
    assert!(!layout.state_path().exists());
}

/// KT-1727 fourth review — a process the build left keeps a file of the target
/// open past the freeze: what it writes after the seed is kept never reaches it.
#[cfg(target_os = "macos")] // file held open past the freeze; macOS Seatbelt sandbox-exec
#[test]
fn a_file_held_open_across_the_freeze_never_changes_the_kept_target() {
    use std::io::Write;
    let (_tmp, repo) = repo();
    let held: Arc<Mutex<Option<std::fs::File>>> = Arc::new(Mutex::new(None));
    let holder = held.clone();
    let builds = Builds::doing(move |probe| {
        let rlib = target_of(probe).join("debug/deps/libx.rlib");
        std::fs::create_dir_all(rlib.parent().unwrap()).unwrap();
        std::fs::write(&rlib, "built").unwrap();
        let file = std::fs::OpenOptions::new()
            .append(true)
            .open(&rlib)
            .unwrap();
        *holder.lock().unwrap() = Some(file);
    });

    let outcome = refresh_with(&repo, &plan(), &builds);

    assert!(matches!(outcome, SeedRefresh::Built { .. }), "{outcome:?}");
    let mut file = held.lock().unwrap().take().unwrap();
    file.write_all(b" and tampered").unwrap();
    file.sync_all().unwrap();
    let layout = SeedLayout::of(&repo, "integ");
    assert_eq!(
        std::fs::read_to_string(layout.target.join("debug/deps/libx.rlib")).unwrap(),
        "built"
    );
}

/// KT-1727 fifth review — a process the build left holds a directory of the
/// target open: what it plants through it once the checks have run never
/// reaches the kept target.
#[cfg(target_os = "macos")] // dir fd and libc::symlinkat; macOS Seatbelt sandbox-exec
#[test]
fn a_directory_held_open_across_the_checks_never_changes_the_kept_target() {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    let (tmp, repo) = repo();
    let outside = tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    let held: Arc<Mutex<Option<(std::fs::File, std::fs::File)>>> = Arc::new(Mutex::new(None));
    let holder = held.clone();
    let builds = Builds::doing(move |probe| {
        let deps = target_of(probe).join("debug/deps");
        std::fs::create_dir_all(&deps).unwrap();
        std::fs::write(deps.join("libx.rlib"), "built").unwrap();
        let dir = std::fs::File::open(&deps).unwrap();
        let file = std::fs::OpenOptions::new()
            .append(true)
            .open(deps.join("libx.rlib"))
            .unwrap();
        *holder.lock().unwrap() = Some((dir, file));
    });
    let (planter, to) = (held.clone(), outside.clone());
    test_hook::set("seed-checked", move || {
        let guard = planter.lock().unwrap();
        let (dir, file) = guard.as_ref().unwrap();
        let target = std::ffi::CString::new(to.to_str().unwrap()).unwrap();
        let name = std::ffi::CString::new("planted").unwrap();
        // SAFETY: NUL-terminated strings and an open directory descriptor.
        unsafe { libc::symlinkat(target.as_ptr(), dir.as_raw_fd(), name.as_ptr()) };
        let _ = (&*file).write_all(b" and tampered");
    });

    let outcome = refresh_with(&repo, &plan(), &builds);
    test_hook::clear();

    assert!(matches!(outcome, SeedRefresh::Built { .. }), "{outcome:?}");
    let layout = SeedLayout::of(&repo, "integ");
    let deps = layout.target.join("debug/deps");
    assert!(std::fs::symlink_metadata(deps.join("planted")).is_err());
    assert_eq!(
        std::fs::read_to_string(deps.join("libx.rlib")).unwrap(),
        "built"
    );
}

/// KT-2260 — a seed build's bound is half again its longest measured build,
/// capped at 3 h; 90 min before any measure.
#[test]
fn kt2260_a_seed_build_is_bounded_by_its_longest_build_and_a_half_capped_at_three_hours() {
    assert_eq!(bound_for(None), Duration::from_secs(90 * 60));
    assert_eq!(bound_for(Some(0)), DEFAULT_BUILD_BOUND);
    assert_eq!(
        bound_for(Some(51 * 60_000)),
        Duration::from_secs(76 * 60 + 30)
    );
    assert_eq!(bound_for(Some(10 * 3_600_000)), MAX_BUILD_BOUND);
    assert_eq!(bound_for(Some(u64::MAX)), MAX_BUILD_BOUND);

    let (_tmp, repo) = repo();
    let layout = SeedLayout::of(&repo, "integ");
    assert_eq!(build_bound(&layout), DEFAULT_BUILD_BOUND);

    // A build cut at its bound took at least that long.
    let cut = Arc::new(Builds {
        ok: false,
        calls: Mutex::new(Vec::new()),
        on_build: Some(Box::new(|_: &ProbeCommand| {
            std::thread::sleep(Duration::from_millis(400))
        })),
    });
    let given = inputs(&plan());
    let outcome = refresh(
        &RefreshRequest {
            timeout: Duration::from_millis(300),
            ..request(&repo, &|_| Some(given.clone()), BRIEF_LOCK_WAIT, None)
        },
        &sandboxed(&cut),
        &CancellationToken::new(),
    );
    assert!(matches!(outcome, SeedRefresh::Failed { .. }), "{outcome:?}");
    let cut_bound = build_bound(&layout);
    assert!(
        cut_bound >= bound_for(Some(400)) && cut_bound < DEFAULT_BUILD_BOUND,
        "{cut_bound:?}"
    );

    // A longer build that ends is the new measure.
    commit_change(&repo, "README.md", "two\n");
    let slow = Builds::doing(|_| std::thread::sleep(Duration::from_secs(1)));
    let SeedRefresh::Built { build_ms, .. } = refresh_with(&repo, &plan(), &slow) else {
        panic!("the seed is built");
    };
    assert_eq!(build_bound(&layout), bound_for(Some(build_ms)));

    // A shorter one (nothing it compiles changed) keeps it.
    commit_change(&repo, "README.md", "three\n");
    let quick = refresh_with(&repo, &plan(), &Builds::new(true));
    assert!(
        matches!(quick, SeedRefresh::Built { rebuilt: true, .. }),
        "{quick:?}"
    );
    assert_eq!(build_bound(&layout), bound_for(Some(build_ms)));
}

// ─── KT-2244: build outputs name the target they live in ─────────────────────

use crate::core::integration_seed_relocate::{relocate, Durability};

/// The text files of `debug` (its fingerprints, incremental data and objects
/// aside) that hold `needle`. A `root-output` is not one: Cargo reads it only
/// to relocate `output` from the directory it names to its own.
fn files_naming(debug: &Path, needle: &Path) -> Vec<PathBuf> {
    let needle = needle.as_os_str().as_encoded_bytes();
    let mut named = Vec::new();
    let mut pending = vec![debug.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let kind = entry.file_type().unwrap();
            let name = entry.file_name();
            if kind.is_dir() {
                if !(dir == debug && (name == ".fingerprint" || name == "incremental")) {
                    pending.push(entry.path());
                }
            } else if kind.is_file() && name != "root-output" {
                let bytes = std::fs::read(entry.path()).unwrap();
                if !bytes.contains(&0) && bytes.windows(needle.len()).any(|w| w == needle) {
                    named.push(entry.path());
                }
            }
        }
    }
    named.sort();
    named
}

/// What a build script like utoipa-swagger-ui's writes: an `embed.rs` naming a
/// file of its `OUT_DIR` by its absolute path.
fn embed_naming(target: &Path) -> String {
    format!(
        "pub const A: &[u8] = include_bytes!(\"{}/debug/build/ui-1111/out/a.js\");\n",
        target.display()
    )
}

fn embed_of(target: &Path) -> PathBuf {
    target.join("debug/build/ui-1111/out/embed.rs")
}

/// Builds as such a build script and rustc would: its `embed.rs` names the
/// target the build was given, and the library's dep-info names that file.
fn embedding_builds() -> Arc<Builds> {
    Builds::doing(|probe| {
        let target = target_of(probe);
        if !embed_of(&target).exists() {
            write(&embed_of(&target), &embed_naming(&target));
            write(&target.join("debug/build/ui-1111/out/a.js"), "a");
            write(
                &target.join("debug/deps/ui-1111.d"),
                &format!(
                    "{0}/debug/deps/libui-1111.rmeta: {0}/debug/build/ui-1111/out/embed.rs \
                     {0}/debug/build/ui-1111/out/a.js\n",
                    target.display()
                ),
            );
            std::fs::create_dir_all(target.join("debug/.fingerprint/ui-1111")).unwrap();
        }
    })
}

#[cfg(unix)] // the fixture needs the POSIX Cargo path rewriter (KT-2244)
#[test]
fn a_kept_integration_seed_target_never_names_the_build_directory_it_was_built_in() {
    let (_tmp, repo) = repo();
    let layout = SeedLayout::of(&repo, "integ");

    let outcome = refresh_with(&repo, &plan(), &embedding_builds());

    assert!(matches!(outcome, SeedRefresh::Built { .. }), "{outcome:?}");
    assert_eq!(
        std::fs::read_to_string(embed_of(&layout.target)).unwrap(),
        embed_naming(&layout.target)
    );
    let debug = layout.target.join("debug");
    assert_eq!(
        files_naming(&debug, &layout.root.join(BUILD_PREFIX)),
        Vec::<PathBuf>::new()
    );
    assert_eq!(read_state(&layout).unwrap().relocation, RELOCATION);
}

#[cfg(unix)] // the fixture needs the POSIX Cargo path rewriter (KT-2244)
#[test]
fn the_kept_integration_seed_target_moved_into_the_next_build_names_that_build_directory() {
    let (_tmp, repo) = repo();
    let layout = SeedLayout::of(&repo, "integ");
    refresh_with(&repo, &plan(), &embedding_builds());
    commit_change(&repo, "backend/src/lib.rs", "pub fn b() { }\n");
    let seen: Arc<Mutex<Vec<(PathBuf, String)>>> = Arc::default();
    let recorder = seen.clone();
    let builds = Builds::doing(move |probe| {
        let target = target_of(probe);
        let text = std::fs::read_to_string(embed_of(&target)).unwrap();
        recorder.lock().unwrap().push((target, text));
    });

    let outcome = refresh_with(&repo, &plan(), &builds);

    assert!(
        matches!(outcome, SeedRefresh::Built { rebuilt: true, .. }),
        "{outcome:?}"
    );
    let seen = seen.lock().unwrap();
    let (work_target, text) = &seen[0];
    assert_ne!(work_target, &layout.target);
    assert_eq!(
        text,
        &embed_naming(work_target),
        "what the build reads exists"
    );
    assert_eq!(
        std::fs::read_to_string(embed_of(&layout.target)).unwrap(),
        embed_naming(&layout.target)
    );
}

/// KT-2244 — an IO error while the outputs are relocated says nothing of the
/// commit: the refresh fails, nothing is recorded, the next one builds.
#[cfg(unix)] // permissions through std::os::unix
#[test]
fn a_seed_whose_outputs_cannot_be_relocated_fails_without_blocking_the_next_refresh() {
    use std::os::unix::fs::PermissionsExt;
    let (_tmp, repo) = repo();
    let layout = SeedLayout::of(&repo, "integ");
    let root = layout.root.clone();
    test_hook::set("seed-checked", move || {
        for entry in std::fs::read_dir(&root).unwrap().flatten() {
            if entry
                .file_name()
                .to_string_lossy()
                .starts_with(CHECKED_PREFIX)
            {
                let dep_info = entry.path().join("target/debug/deps/ui-1111.d");
                std::fs::set_permissions(dep_info, std::fs::Permissions::from_mode(0o000)).unwrap();
            }
        }
    });
    let outcome = refresh_with(&repo, &plan(), &embedding_builds());
    test_hook::clear();

    assert!(
        matches!(&outcome, SeedRefresh::Failed { reason } if reason.contains("relocated")),
        "{outcome:?}"
    );
    assert!(!layout.failed_path().exists(), "not recorded");
    assert!(read_state(&layout).is_none());
    assert!(!layout.target.exists());

    let outcome = refresh_with(&repo, &plan(), &embedding_builds());

    assert!(
        matches!(outcome, SeedRefresh::Built { rebuilt: true, .. }),
        "{outcome:?}"
    );
    assert_eq!(
        std::fs::read_to_string(embed_of(&layout.target)).unwrap(),
        embed_naming(&layout.target)
    );
}

/// A seed kept before the fix: its outputs name a build directory that is gone,
/// and the owner linked it back by hand (`build-…/target -> ../target`), and
/// the owner's target it was bootstrapped from.
#[cfg(unix)] // creates symlinks through std::os::unix
fn seed_kept_before_the_fix(repo: &Path) -> (SeedLayout, PathBuf) {
    refresh_with(repo, &plan(), &embedding_builds());
    let layout = SeedLayout::of(repo, "integ");
    let gone = layout.root.join("build-61998-1796482439529253000-34");
    write(
        &embed_of(&layout.target),
        &embed_naming(&gone.join("target")),
    );
    write(
        &layout.target.join("debug/build/ui-1111/output"),
        &format!(
            "cargo:rustc-link-search=native={}/target/debug/build/ui-1111/out\n",
            repo.display()
        ),
    );
    std::fs::create_dir_all(&gone).unwrap();
    std::os::unix::fs::symlink("../target", gone.join("target")).unwrap();
    let mut state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(layout.state_path()).unwrap()).unwrap();
    state.as_object_mut().unwrap().remove("relocation");
    std::fs::write(layout.state_path(), serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(read_state(&layout).unwrap().relocation, 0);
    (layout, gone)
}

#[cfg(unix)] // creates symlinks through std::os::unix
fn assert_repaired(layout: &SeedLayout, repo: &Path) {
    assert_eq!(
        std::fs::read_to_string(embed_of(&layout.target)).unwrap(),
        embed_naming(&layout.target)
    );
    let debug = layout.target.join("debug");
    assert_eq!(
        files_naming(&debug, &layout.root.join(BUILD_PREFIX)),
        Vec::<PathBuf>::new()
    );
    assert_eq!(
        files_naming(&debug, &repo.join("target/debug")),
        Vec::<PathBuf>::new(),
        "nothing names the owner's target either"
    );
    assert_eq!(read_state(layout).unwrap().relocation, RELOCATION);
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn an_integration_seed_kept_before_the_fix_is_repaired_once_and_its_hand_made_link_removed() {
    let (_tmp, repo) = repo();
    let (layout, gone) = seed_kept_before_the_fix(&repo);

    let repaired = repair_all(&repo);

    assert_eq!(repaired, std::slice::from_ref(&layout.root));
    assert!(
        std::fs::symlink_metadata(&gone).is_err(),
        "the link made by hand is gone"
    );
    assert_repaired(&layout, &repo);
    let tip = git(&repo, &["rev-parse", "HEAD"]);
    assert!(usable(&repo, "integ", &tip, &seed_key(&plan(), &env())).is_ok());
    // Once: the next pass has nothing to do.
    assert!(repair_all(&repo).is_empty());
}

#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_refresh_at_the_same_tip_repairs_an_integration_seed_kept_before_the_fix() {
    let (_tmp, repo) = repo();
    let (layout, gone) = seed_kept_before_the_fix(&repo);
    let builds = Builds::new(true);

    let outcome = refresh_with(&repo, &plan(), &builds);

    assert!(
        matches!(outcome, SeedRefresh::Built { rebuilt: false, .. }),
        "{outcome:?}"
    );
    assert!(builds.calls().is_empty(), "nothing rebuilt");
    assert!(std::fs::symlink_metadata(&gone).is_err());
    assert_repaired(&layout, &repo);
}

#[test]
fn what_a_crashed_relocation_left_in_the_kept_target_is_swept() {
    let (_tmp, repo) = repo();
    refresh_with(&repo, &plan(), &embedding_builds());
    let layout = SeedLayout::of(&repo, "integ");
    let leftover = layout
        .target
        .join("debug")
        .join(crate::core::integration_seed_relocate::STAGING_DIR);
    write(&leftover.join("0"), "half written");

    repair_all(&repo);

    assert!(!leftover.exists());
}

/// Copy `source` to `destination`, every file with its modification time.
fn copy_with_times(source: &Path, destination: &Path) {
    std::fs::create_dir_all(destination).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        let to = destination.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_with_times(&entry.path(), &to);
        } else {
            std::fs::copy(entry.path(), &to).unwrap();
            let modified = entry.metadata().unwrap().modified().unwrap();
            set_modified(&to, modified);
        }
    }
}

fn set_modified(path: &Path, time: SystemTime) {
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

/// Real Cargo, unconfined, as the seed's builds or a lane's would run.
fn real_cargo(cwd: &Path, target: &Path, args: &[String]) -> std::process::Output {
    std::process::Command::new("cargo")
        .args(args)
        .arg("--verbose")
        .current_dir(cwd)
        .env("CARGO_TARGET_DIR", target)
        .env("CARGO_BUILD_BUILD_DIR", target)
        .env("CARGO_NET_OFFLINE", "true")
        .output()
        .unwrap()
}

/// The real Cargo builds of a refresh.
fn real_builds() -> Arc<Builds> {
    Builds::doing(|probe| {
        let built = real_cargo(&probe.cwd, &target_of(probe), &cargo_args(probe));
        assert!(
            built.status.success(),
            "{}",
            String::from_utf8_lossy(&built.stderr)
        );
    })
}

const SEEDLING_BUILD_RS: &str = r#"fn main() {
    let out = std::env::var("OUT_DIR").unwrap();
    let data = format!("{out}/data.txt");
    std::fs::write(&data, "seven").unwrap();
    let embed = format!("pub const DATA: &[u8] = include_bytes!({data:?});\n");
    std::fs::write(format!("{out}/embed.rs"), embed).unwrap();
    println!("cargo:rerun-if-changed=build.rs");
}
"#;

const SEEDLING_LIB_RS: &str = "include!(concat!(env!(\"OUT_DIR\"), \"/embed.rs\"));\n";

/// The `embed.rs` of the one build script unit of `package` in `debug`.
fn embed_rs_of(debug: &Path, package: &str) -> PathBuf {
    // Cargo 1.100 groups the hashes under a package directory.
    let units = debug.join("build").join(package);
    if units.is_dir() {
        if let Some(embed) = std::fs::read_dir(units)
            .unwrap()
            .flatten()
            .map(|unit| unit.path().join("out/embed.rs"))
            .find(|embed| embed.is_file())
        {
            return embed;
        }
    }
    let prefix = format!("{package}-");
    std::fs::read_dir(debug.join("build"))
        .unwrap()
        .flatten()
        .map(|entry| entry.path().join("out/embed.rs"))
        .find(|embed| {
            embed.exists()
                && embed
                    .parent()
                    .and_then(Path::parent)
                    .and_then(Path::file_name)
                    .is_some_and(|name| name.to_string_lossy().starts_with(&prefix))
        })
        .unwrap_or_else(|| panic!("no embed.rs of {package} in {}", debug.display()))
}

/// KT-2244 — the incident, end to end with real Cargo: a build script writes
/// `include_bytes!("<OUT_DIR>/data.txt")`; the seed is built in its build
/// directory, kept, and that directory pruned; a lane cloned from it, once a
/// refresh moved the seed's target away, compiles its library again.
#[cfg(unix)] // outputs are relocated through POSIX directory fds (rooted_fd)
#[test]
fn a_lane_cloned_from_an_integration_seed_rebuilds_once_the_seed_build_directory_is_pruned() {
    let (tmp, repo) = repo();
    write(
        &repo.join("backend/Cargo.toml"),
        "[package]\nname = \"seedling\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&repo.join("backend/build.rs"), SEEDLING_BUILD_RS);
    write(&repo.join("backend/src/lib.rs"), SEEDLING_LIB_RS);
    let lock = real_cargo(
        &repo.join("backend"),
        &tmp.path().join("lock-target"),
        &["generate-lockfile".into(), "--offline".into()],
    );
    assert!(lock.status.success(), "{lock:?}");
    let tip = commit_change(&repo, "README.md", "seedling\n");

    let outcome = refresh_with(&repo, &plan(), &real_builds());

    assert!(
        matches!(&outcome, SeedRefresh::Built { commit, rebuilt: true, .. } if *commit == tip),
        "{outcome:?}"
    );
    let layout = SeedLayout::of(&repo, "integ");
    // Pruned: no build directory is left, and nothing kept names one.
    sweep(&layout);
    let entries: Vec<String> = std::fs::read_dir(&layout.root)
        .unwrap()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !entries.iter().any(|name| name.starts_with(BUILD_PREFIX)),
        "{entries:?}"
    );
    let seed_debug = layout.target.join("debug");
    assert_eq!(
        files_naming(&seed_debug, &layout.root.join(BUILD_PREFIX)),
        Vec::<PathBuf>::new()
    );
    // Two lanes clone the seed (with its times, as `clonefile` does); only the
    // first is relocated, as a lane's warm-up does.
    let lane = tmp.path().join("lane");
    let unrelocated = tmp.path().join("unrelocated");
    for at in [&lane, &unrelocated] {
        copy_with_times(&layout.checkout, &at.join("worktree"));
        copy_with_times(&seed_debug, &at.join("target/debug"));
        write(
            &at.join("worktree/backend/src/lib.rs"),
            &format!("{SEEDLING_LIB_RS}pub fn edited() {{}}\n"),
        );
    }
    let report = relocate(
        &lane.join("target/debug"),
        &lane.join("target"),
        Durability::Throwaway,
    )
    .unwrap();
    assert!(report.files >= 1, "{report:?}");
    assert_eq!(report.from, std::slice::from_ref(&layout.target));
    // A refresh moves the seed's target away.
    std::fs::rename(&layout.target, tmp.path().join("moved-away")).unwrap();
    let build = plan()[0].args.clone();

    let relocated = real_cargo(&lane.join("worktree"), &lane.join("target"), &build);
    let left = real_cargo(
        &unrelocated.join("worktree"),
        &unrelocated.join("target"),
        &build,
    );

    let stderr = String::from_utf8_lossy(&relocated.stderr);
    assert!(relocated.status.success(), "{stderr}");
    assert!(
        !stderr.contains("build-script-build`") && !stderr.contains("build_script_build`"),
        "the build script did not run again: its outputs were relocated\n{stderr}"
    );
    // Without the relocation, the lane fails as in the incident.
    let stderr = String::from_utf8_lossy(&left.stderr);
    assert!(!left.status.success(), "{stderr}");
    assert!(stderr.contains("couldn't read"), "{stderr}");
}

/// KT-2244 — a seed's first build starts from the owner's target, whose
/// dependency outputs name it: kept, they would break once the owner cleans
/// it. The seed names its own target; the owner's `debug/` removed, a lane
/// cloned from the seed compiles that dependency again, its build script not
/// rerun.
#[cfg(unix)] // outputs are relocated through POSIX directory fds (rooted_fd)
#[test]
fn a_seed_bootstrapped_from_the_owner_target_never_names_it_and_its_lanes_build_once_it_is_cleaned()
{
    let (tmp, repo) = repo();
    let tmp = tmp.path().canonicalize().unwrap();
    // A dependency outside the checkout with an embedding build script: what the
    // bootstrap keeps (a registry crate such as utoipa-swagger-ui).
    let vendor = tmp.join("vendor/embedder");
    write(
        &vendor.join("Cargo.toml"),
        "[package]\nname = \"embedder\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write(&vendor.join("build.rs"), SEEDLING_BUILD_RS);
    write(&vendor.join("src/lib.rs"), SEEDLING_LIB_RS);
    write(
        &repo.join("backend/Cargo.toml"),
        &format!(
            "[package]\nname = \"seedling\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n\
             [dependencies]\nembedder = {{ path = {:?} }}\n",
            vendor.display().to_string()
        ),
    );
    write(
        &repo.join("backend/src/lib.rs"),
        "pub fn data() -> &'static [u8] { embedder::DATA }\n",
    );
    let lock = real_cargo(
        &repo.join("backend"),
        &tmp.join("lock-target"),
        &["generate-lockfile".into(), "--offline".into()],
    );
    assert!(lock.status.success(), "{lock:?}");
    commit_change(&repo, "README.md", "seedling\n");
    // The owner's own build, in the main checkout's target.
    let owner_target = repo.join("target");
    let build = plan()[0].args.clone();
    let owned = real_cargo(&repo, &owner_target, &build);
    assert!(owned.status.success(), "{owned:?}");
    let owner_embed = embed_rs_of(&owner_target.join("debug"), "embedder");
    let owner_built = std::fs::metadata(&owner_embed).unwrap().modified().unwrap();
    let given = SeedInputs {
        bootstrap: Some((owner_target.clone(), repo.clone())),
        ..inputs(&plan())
    };

    let outcome = refresh(
        &request(&repo, &|_| Some(given.clone()), BRIEF_LOCK_WAIT, None),
        &sandboxed(&real_builds()),
        &CancellationToken::new(),
    );

    assert!(
        matches!(outcome, SeedRefresh::Built { rebuilt: true, .. }),
        "{outcome:?}"
    );
    let layout = SeedLayout::of(&repo, "integ");
    let seed_debug = layout.target.join("debug");
    let seed_embed = embed_rs_of(&seed_debug, "embedder");
    // Without copy-on-write (ext4), a seed has nothing to start from and builds all.
    let clones =
        crate::core::task_worker_lane_warm::clone_tree(&vendor, &tmp.join("probe")).is_ok();
    let seed_built = std::fs::metadata(&seed_embed).unwrap().modified().unwrap();
    assert_eq!(
        seed_built == owner_built,
        clones,
        "where it can be cloned, the dependency comes from the owner's target"
    );
    assert!(
        std::fs::read_to_string(&seed_embed)
            .unwrap()
            .contains(&layout.target.display().to_string()),
        "the seed's embed.rs names its own target"
    );
    assert_eq!(
        files_naming(&seed_debug, &owner_target.join("debug")),
        Vec::<PathBuf>::new()
    );
    // The owner cleans its target; a lane clones the seed, which then moves.
    std::fs::remove_dir_all(owner_target.join("debug")).unwrap();
    let lane = tmp.join("lane");
    copy_with_times(&layout.checkout, &lane.join("worktree"));
    copy_with_times(&seed_debug, &lane.join("target/debug"));
    relocate(
        &lane.join("target/debug"),
        &lane.join("target"),
        Durability::Throwaway,
    )
    .unwrap();
    std::fs::rename(&layout.target, tmp.join("moved-away")).unwrap();
    // The dependency's library compiles again (its build script does not).
    set_modified(
        &vendor.join("src/lib.rs"),
        SystemTime::now() + Duration::from_secs(5),
    );

    let built = real_cargo(&lane.join("worktree"), &lane.join("target"), &build);

    let stderr = String::from_utf8_lossy(&built.stderr);
    assert!(built.status.success(), "{stderr}");
    assert!(stderr.contains("Compiling embedder"), "{stderr}");
    assert!(
        !stderr.contains("build-script-build`") && !stderr.contains("build_script_build`"),
        "the build script did not run again\n{stderr}"
    );
}
