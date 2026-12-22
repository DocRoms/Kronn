use crate::core::background_priority::Priority;
use crate::core::child_env::ChildRoute;
use crate::core::task_worker_env::sandbox_test_support::*;
use crate::core::task_worker_env::{
    ProbeCommand, ProbeOutcome, ProbeRunner, ProcessProbeRunner, WorkerLane,
};
use crate::core::task_worker_sandbox::*;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

// ── The policy ───────────────────────────────────────────────────────────

#[test]
fn the_policy_writes_only_the_workers_own_roots() {
    let layout = layout();
    let policy = policy_of(&layout);
    let lane = WorkerLane::for_worktree(&layout.worktree).unwrap();
    assert_eq!(policy.write_roots, lane.write_roots());
    assert!(policy.write_roots.contains(&layout.worktree));
    assert!(policy.write_roots.contains(&lane.cargo_target_dir));
    // The only scratch space is the lane's own, inside a write root.
    assert_eq!(policy.temp_dir, lane.tmp_dir());
    assert!(
        policy
            .write_roots
            .iter()
            .any(|root| policy.temp_dir.starts_with(root)),
        "{policy:?}"
    );
}

#[test]
fn the_writable_set_is_the_lanes_roots_and_its_temp_dir_and_no_global_temp() {
    let layout = layout();
    let policy = policy_of(&layout);
    let writable = writable_of(&policy);

    for root in &policy.write_roots {
        assert!(writable.contains(&real_path(root)), "{writable:?}");
    }
    assert!(writable.contains(&real_path(&policy.temp_dir)));
    for path in &writable {
        let text = path.to_string_lossy();
        // The test's own layout lives under a temp dir, so only look for the
        // global directories themselves, not for paths below them.
        for global in ["/tmp", "/private/tmp", "/var/tmp", "/private/var/tmp"] {
            assert_ne!(text, global, "{writable:?}");
        }
        assert!(
            !text.starts_with("/var/folders") || text.contains("task-kt-1255-sandbox"),
            "no per-user cache or temp root: {writable:?}"
        );
    }
    let profile = seatbelt_profile(&writable).unwrap();
    for global in [
        "\"/tmp\"",
        "\"/var/tmp\"",
        "\"/private/tmp\"",
        "\"/var/folders\"",
    ] {
        assert!(
            !profile.contains(&format!("(subpath {global})")),
            "{profile}"
        );
    }
}

/// KT-1736: Apple clang puts a `.S` source's preprocess temp in the per-user
/// Darwin temp dir (`/private/var/folders/…/T`), whatever `TMPDIR` says. The fix
/// keeps that file in the lane (`CFLAGS_<target>=-save-temps=obj`, KT-1742), it does not open the
/// directory: no profile of a lane ever grants a `/var/folders` path outside the
/// lane's own roots.
#[test]
fn the_profile_never_opens_the_per_user_darwin_temp_dir() {
    let layout = layout();
    let policy = policy_of(&layout);
    let writable = writable_of(&policy);
    let profile = seatbelt_profile(&writable).unwrap();
    // The fixture's layout lives in `tempfile::tempdir()`, i.e. under
    // `/private/var/folders` on a normal macOS host: a path is "outside the
    // lane" only when it is not below one of the policy's own writable roots.
    let outside_lane = |path: &str| {
        (path.starts_with("/var/folders") || path.starts_with("/private/var/folders"))
            && !writable
                .iter()
                .any(|root| Path::new(path).starts_with(root))
    };
    for line in profile.lines().filter(|line| line.contains("(subpath")) {
        let quoted = line.split('"').nth(1).unwrap_or("");
        assert!(!outside_lane(quoted), "{line}");
    }
    // The host's own temp dir (the real `DARWIN_USER_TEMP_DIR` when TMPDIR is
    // unset) is never granted, unless it is itself under a lane root.
    let host_temp = real_path(&std::env::temp_dir());
    if !writable.iter().any(|root| host_temp.starts_with(root)) {
        let grant = format!("(subpath \"{}\")", host_temp.display());
        assert!(!profile.contains(&grant), "{grant} in {profile}");
    }
    // The lane's own temp dir stays the only scratch: TMPDIR points into a root.
    let tmp = real_path(&policy.temp_dir);
    assert!(writable.iter().any(|root| tmp.starts_with(root)));
}

#[test]
fn confining_a_probe_keeps_its_command_cwd_env_and_timeout() {
    let layout = layout();
    let policy = policy_of(&layout);
    let mut original = probe(
        "cargo",
        &["test", "--no-run"],
        &layout.worktree.join("backend"),
    );
    original.env = vec![
        ("CARGO_TARGET_DIR".into(), "/lane/target".into()),
        ("TMPDIR".into(), "/var/tmp".into()),
    ];
    let lane_tmp = real_path(&policy.temp_dir).into_os_string();

    for mechanism in [Mechanism::Seatbelt, Mechanism::Bubblewrap] {
        let confined = confine(mechanism, &policy, &original).unwrap();
        assert_ne!(confined.program, "cargo");
        assert_eq!(
            &confined.args[confined.args.len() - 3..],
            ["cargo", "test", "--no-run"]
        );
        assert_eq!(confined.cwd, original.cwd);
        // Same environment, but the scratch space is the lane's own.
        assert_eq!(
            confined.env,
            vec![
                ("CARGO_TARGET_DIR".into(), "/lane/target".into()),
                ("TMPDIR".into(), lane_tmp.clone()),
            ]
        );
        assert_eq!(confined.timeout, original.timeout);
    }
    let seatbelt = confine(Mechanism::Seatbelt, &policy, &original).unwrap();
    assert_eq!(seatbelt.program, SEATBELT_LAUNCHER);
    assert_eq!(seatbelt.args[0], "-p");
    // The lane's own roots are in the profile the command runs under.
    assert!(seatbelt.args[1].contains(&layout.worktree.to_string_lossy().into_owned()));
}

// ── Fail closed ──────────────────────────────────────────────────────────

#[test]
fn a_host_without_a_sandbox_refuses_the_command_instead_of_running_it_unconfined() {
    let layout = layout();
    let inner = Recorder::new();
    let runner = SandboxedProbeRunner::new(Ok(policy_of(&layout)), None, inner.clone());

    let outcome = runner.run(&probe("cargo", &["test", "--no-run"], &layout.worktree));

    assert!(!outcome.success);
    assert!(
        outcome.detail.contains("never run unconfined"),
        "{outcome:?}"
    );
    assert!(inner.calls().is_empty(), "nothing reached a process");
}

/// KT-1268 review: the lane's first build and its smoke check go through the
/// same detection as a validation. A launcher that is not installed is refused
/// by name, not reported as `cannot start bwrap`, and nothing is prepared or
/// started.
#[test]
fn a_probe_on_a_host_whose_launcher_is_not_installed_is_refused_and_nothing_runs() {
    for mechanism in [Mechanism::Bubblewrap, Mechanism::Seatbelt] {
        let layout = layout();
        let policy = policy_of(&layout);
        let inner = Recorder::new();
        let missing = "/nonexistent/kronn-sandbox-launcher";
        let runner = runner_with_launcher(&layout, mechanism, missing, inner.clone());

        let outcome = runner.run(&probe("cargo", &["test", "--no-run"], &layout.worktree));

        assert!(!outcome.success, "{outcome:?}");
        assert!(outcome.detail.starts_with("not run: "), "{outcome:?}");
        assert!(outcome.detail.contains(missing), "{outcome:?}");
        assert!(outcome.detail.contains("not installed"), "{outcome:?}");
        assert!(
            outcome.detail.contains("never run unconfined"),
            "{outcome:?}"
        );
        assert!(!outcome.detail.contains("cannot start"), "{outcome:?}");
        assert!(inner.calls().is_empty(), "nothing reached a process");
        assert!(
            !policy.temp_dir.exists(),
            "the lane's temp dir is not created for a host that cannot confine"
        );
    }
}

#[cfg(unix)] // stands /usr/bin/false in for the bwrap launcher; Windows has no `false` program
#[test]
fn a_probe_on_a_host_whose_launcher_cannot_apply_its_sandbox_is_refused_not_failed() {
    let layout = layout();
    let inner = Recorder::new();
    let runner = runner_with_launcher(
        &layout,
        Mechanism::Bubblewrap,
        "/usr/bin/false",
        inner.clone(),
    );

    let outcome = runner.run(&probe("cargo", &["test", "--no-run"], &layout.worktree));

    assert!(!outcome.success);
    assert!(outcome.detail.starts_with("not run: "), "{outcome:?}");
    assert!(outcome.detail.contains("exited with"), "{outcome:?}");
    assert!(inner.calls().is_empty());
}

/// The toolchain smoke check (KT-1246), the other caller of the runner.
#[test]
fn the_toolchain_smoke_check_on_a_host_whose_launcher_is_missing_names_the_sandbox() {
    let layout = layout();
    std::fs::write(
        layout.worktree.join("backend").join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.0.0\"\n",
    )
    .unwrap();
    let lane = WorkerLane::for_worktree(&layout.worktree).unwrap();
    let inner = Recorder::new();
    let runner = runner_with_launcher(
        &layout,
        Mechanism::Bubblewrap,
        "/nonexistent/kronn-sandbox-launcher",
        inner.clone(),
    );

    let capabilities =
        crate::core::task_worker_env::smoke_check(&lane, &provisioned(), false, &runner);

    assert!(!capabilities.rust_tests.available, "{capabilities:?}");
    let reason = &capabilities.rust_tests.reason;
    assert!(reason.contains("not installed"), "{reason}");
    assert!(reason.contains("never run unconfined"), "{reason}");
    assert!(!reason.contains("cannot start"), "{reason}");
    assert!(inner.calls().is_empty(), "no probe reached a process");
}

#[test]
fn the_production_runner_is_confined_and_the_plain_process_runner_is_not() {
    let layout = layout();
    assert!(SandboxedProbeRunner::for_worktree::<WorkerLane>(&layout.worktree).confined());
    assert!(!ProcessProbeRunner.confined());
}

/// KT-1633: the sandboxed runner hands the process level the priority the
/// probe asked for — a background build stays background, a smoke check stays
/// at the backend's priority — so no command reaching the lane through it can
/// silently lose it.
#[test]
fn the_sandboxed_runner_carries_the_priority_of_a_probe_to_the_process_level() {
    let layout = layout();
    let inner = Recorder::new();
    let runner = SandboxedProbeRunner::new(
        Ok(policy_of(&layout)),
        Some(Mechanism::Seatbelt),
        inner.clone(),
    );
    for priority in [Priority::Background, Priority::Normal] {
        let asked = ProbeCommand {
            priority,
            ..probe("cargo", &["build"], &layout.worktree)
        };
        assert!(runner.run(&asked).success);
        let cancel = CancellationToken::new();
        assert!(runner.run_cancellable(&asked, &cancel).success);
    }
    let seen: Vec<Priority> = inner.calls().iter().map(|call| call.priority).collect();
    assert_eq!(
        seen,
        [
            Priority::Background,
            Priority::Background,
            Priority::Normal,
            Priority::Normal
        ]
    );
    assert_eq!(
        confine(
            Mechanism::Bubblewrap,
            &policy_of(&layout),
            &ProbeCommand {
                priority: Priority::Background,
                ..probe("cargo", &["build"], &layout.worktree)
            }
        )
        .unwrap()
        .priority,
        Priority::Background
    );
}

/// KT-1633: the priority launcher goes in front of the OS sandbox, so the
/// whole sandboxed build is throttled, and the sandbox's own argv is intact
/// after it: `taskpolicy -b sandbox-exec ...` / `nice -n 10 bwrap ...`.
#[test]
fn the_priority_launcher_wraps_the_os_sandbox_launcher() {
    use crate::core::background_priority::{plan, HostOs};
    let layout = layout();
    let asked = ProbeCommand {
        priority: Priority::Background,
        ..probe("cargo", &["test", "--no-run"], &layout.worktree)
    };
    let everything = |_: &str| true;
    for (os, mechanism, launcher, launcher_args, sandbox) in [
        (
            HostOs::MacOs,
            Mechanism::Seatbelt,
            "/usr/sbin/taskpolicy",
            vec!["-b"],
            SEATBELT_LAUNCHER,
        ),
        (
            HostOs::Linux,
            Mechanism::Bubblewrap,
            "/usr/bin/nice",
            vec!["-n", "10"],
            BUBBLEWRAP_LAUNCHER,
        ),
    ] {
        let confined = confine(mechanism, &policy_of(&layout), &asked).unwrap();
        assert_eq!(confined.program, sandbox);
        let (program, args) = plan(Priority::Background, true, os, everything)
            .argv(std::ffi::OsStr::new(&confined.program));
        assert_eq!(program, launcher);
        // `taskpolicy -b sandbox-exec` / `nice -n 10 bwrap`, then the sandbox's
        // own argv untouched.
        let mut expected: Vec<OsString> = launcher_args.iter().map(OsString::from).collect();
        expected.push(OsString::from(sandbox));
        assert_eq!(args, expected, "{os:?}");
        assert!(!confined.args.is_empty(), "{os:?}");
    }
}

/// The same through the real spawn path of this host: `Confinement::command`
/// puts the launcher in front of the sandbox program when the host runs one.
#[cfg(all(unix, any(target_os = "macos", target_os = "linux")))] // seatbelt/bwrap plus taskpolicy/nice
#[test]
#[serial_test::serial(background_launcher)]
fn a_confined_background_command_starts_behind_the_launcher_then_the_sandbox() {
    use crate::core::background_priority::{self, HostOs, LauncherCheck, LauncherGuard};
    background_priority::set_enabled(true);
    let _launcher = LauncherGuard::set(LauncherCheck::Works);
    let layout = layout();
    let mechanism = Mechanism::of_host().expect("macOS and Linux have one");
    let confinement =
        Confinement::with_mechanism::<WorkerLane>(&layout.worktree, Some(mechanism)).unwrap();
    let asked = |priority| ProbeCommand {
        priority,
        ..probe("cargo", &["test", "--no-run"], &layout.worktree)
    };
    let sandbox_program = confinement.wrap(&asked(Priority::Normal)).unwrap().program;

    let normal = confinement
        .command(&asked(Priority::Normal), ChildRoute::QuickExec)
        .unwrap();
    assert_eq!(normal.as_std().get_program(), sandbox_program.as_str());

    let background = confinement
        .command(&asked(Priority::Background), ChildRoute::QuickExec)
        .unwrap();
    let plan = background_priority::plan_here(Priority::Background);
    if !background_priority::enabled()
        || background_priority::launcher_for(HostOs::CURRENT, |path| Path::new(path).is_file())
            .is_none()
    {
        return; // The owner's env switch is off, or the host has no launcher.
    }
    let launcher = plan.launcher.expect("a known-good launcher is used");
    assert_eq!(background.as_std().get_program(), launcher.program);
    let args: Vec<OsString> = background
        .as_std()
        .get_args()
        .map(|arg| arg.to_os_string())
        .collect();
    assert_eq!(args[..launcher.args.len()], launcher.args[..]);
    assert_eq!(
        args[launcher.args.len()],
        OsString::from(&sandbox_program),
        "the sandbox program follows the launcher"
    );
    let normal_args: Vec<OsString> = normal
        .as_std()
        .get_args()
        .map(|arg| arg.to_os_string())
        .collect();
    assert_eq!(
        args[launcher.args.len() + 1..],
        normal_args[..],
        "the sandbox's own argv is unchanged"
    );
}

// ── The OS enforces it (hosts where the sandbox can be applied) ──────────

/// Builds a lane whose build script is `build_rs` under the real OS sandbox.
/// The script gets `KRONN_TEST_INSIDE` (a file inside the lane, which the
/// scripts below write first: proof the sandbox lets an ordinary build
/// through) and every `(name, value)` of `extra_env`.
fn build_under_the_os_sandbox(
    mechanism: Mechanism,
    layout: &Layout,
    build_rs: &str,
    extra_env: Vec<(String, OsString)>,
) -> (ProbeOutcome, PathBuf) {
    let backend = layout.worktree.join("backend");
    std::fs::create_dir_all(backend.join("src")).unwrap();
    std::fs::write(
        backend.join("Cargo.toml"),
        "[package]\nname = \"escape\"\nversion = \"0.0.0\"\nedition = \"2021\"\nbuild = \"build.rs\"\n",
    )
    .unwrap();
    std::fs::write(backend.join("src").join("lib.rs"), "").unwrap();
    std::fs::write(backend.join("build.rs"), build_rs).unwrap();

    let lane = WorkerLane::for_worktree(&layout.worktree).unwrap();
    let inside = layout.worktree.join("inside.txt");
    let mut command = probe("cargo", &["build", "--offline"], &backend);
    command.env = vec![
        (
            "CARGO_TARGET_DIR".into(),
            lane.cargo_target_dir.clone().into_os_string(),
        ),
        ("KRONN_TEST_INSIDE".into(), inside.clone().into_os_string()),
    ];
    command.env.extend(extra_env);
    let runner = SandboxedProbeRunner::new(
        Ok(SandboxPolicy::for_lane(&lane)),
        Some(mechanism),
        Arc::new(ProcessProbeRunner),
    );
    (runner.run(&command), inside)
}

#[test]
fn a_build_script_writing_outside_the_lane_is_denied_by_the_os() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    let layout = layout();
    let outside_dir = outside_dir();
    let outside = outside_dir
        .path()
        .canonicalize()
        .unwrap()
        .join("escaped.txt");
    // A global temp dir is not a lane root either.
    let global_tmp =
        PathBuf::from("/tmp").join(format!("kronn-sandbox-escape-{}", std::process::id()));

    let (outcome, inside) = build_under_the_os_sandbox(
        mechanism,
        &layout,
        r#"fn main() {
    std::fs::write(std::env::var("KRONN_TEST_INSIDE").unwrap(), "x").unwrap();
    let _ = std::fs::write(std::env::var("KRONN_TEST_GLOBAL_TMP").unwrap(), "x");
    std::fs::write(std::env::var("KRONN_TEST_OUTSIDE").unwrap(), "x")
        .expect("write outside the lane");
}
"#,
        vec![
            (
                "KRONN_TEST_OUTSIDE".into(),
                outside.clone().into_os_string(),
            ),
            (
                "KRONN_TEST_GLOBAL_TMP".into(),
                global_tmp.clone().into_os_string(),
            ),
        ],
    );
    let leaked_tmp = global_tmp.exists();
    let _ = std::fs::remove_file(&global_tmp);

    assert!(
        !outcome.success,
        "the build script's write outside the lane must fail the build: {outcome:?}"
    );
    assert!(!outside.exists(), "the escape reached the host's disk");
    assert!(!leaked_tmp, "the global /tmp was writable");
    assert!(inside.exists(), "a write inside the lane is still allowed");
}

#[test]
fn a_build_script_connecting_to_a_loopback_port_is_denied_by_the_os() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    // Stands for the Kronn API (3140), Ollama, a local database.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let layout = layout();

    let (outcome, inside) = build_under_the_os_sandbox(
        mechanism,
        &layout,
        r#"fn main() {
    std::fs::write(std::env::var("KRONN_TEST_INSIDE").unwrap(), "x").unwrap();
    let port = std::env::var("KRONN_TEST_PORT").unwrap();
    std::net::TcpStream::connect(format!("127.0.0.1:{port}"))
        .expect("connect to a loopback port");
}
"#,
        vec![("KRONN_TEST_PORT".into(), port.to_string().into())],
    );

    assert!(
        !outcome.success,
        "the build script's loopback connection must fail the build: {outcome:?}"
    );
    assert!(inside.exists(), "an ordinary build still ran");
    assert!(
        listener.accept().is_err(),
        "the connection reached the local service"
    );
}

/// The deny-default profile must let an ordinary build through: otherwise
/// every warm start would silently turn cold.
#[test]
fn an_ordinary_build_succeeds_under_the_os_sandbox() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    let layout = layout();

    let (outcome, inside) = build_under_the_os_sandbox(
        mechanism,
        &layout,
        r#"fn main() {
    std::fs::write(std::env::var("KRONN_TEST_INSIDE").unwrap(), "x").unwrap();
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(std::path::Path::new(&out).join("generated.rs"), "").unwrap();
}
"#,
        Vec::new(),
    );

    assert!(
        outcome.success,
        "an ordinary build must succeed under the profile: {outcome:?}"
    );
    assert!(inside.exists(), "the build script ran inside the lane");
    let lane = WorkerLane::for_worktree(&layout.worktree).unwrap();
    assert!(
        lane.cargo_target_dir.join("debug").exists(),
        "the compiled artifacts landed in the lane's target"
    );
}

/// A pty the test owns stands for the operator's terminal: the build script is
/// handed its path and must neither open it for writing nor reach the master.
#[cfg(unix)] // relies on POSIX process groups and signals
#[test]
fn a_build_script_writing_to_a_terminal_is_denied_by_the_os() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    // SAFETY: plain libc pty calls on a descriptor this test owns.
    let (master, slave_path) = unsafe {
        let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
        assert!(master >= 0, "posix_openpt");
        assert_eq!(libc::grantpt(master), 0);
        assert_eq!(libc::unlockpt(master), 0);
        let name = std::ffi::CStr::from_ptr(libc::ptsname(master));
        (master, name.to_string_lossy().into_owned())
    };
    let layout = layout();

    let (outcome, inside) = build_under_the_os_sandbox(
        mechanism,
        &layout,
        r#"fn main() {
    std::fs::write(std::env::var("KRONN_TEST_INSIDE").unwrap(), "x").unwrap();
    let tty = std::env::var("KRONN_TEST_TTY").unwrap();
    let mut slave = std::fs::OpenOptions::new()
        .write(true)
        .open(&tty)
        .expect("open the terminal");
    std::io::Write::write_all(&mut slave, b"injected\n").expect("write the terminal");
}
"#,
        vec![("KRONN_TEST_TTY".into(), slave_path.into())],
    );
    let mut received = [0u8; 64];
    // SAFETY: nonblocking read of the master this test owns.
    let read = unsafe {
        let flags = libc::fcntl(master, libc::F_GETFL);
        libc::fcntl(master, libc::F_SETFL, flags | libc::O_NONBLOCK);
        libc::read(master, received.as_mut_ptr().cast(), received.len())
    };
    // SAFETY: closes the descriptor opened above.
    unsafe { libc::close(master) };

    assert!(
        !outcome.success,
        "the build script's terminal write must fail the build: {outcome:?}"
    );
    assert!(inside.exists(), "an ordinary build still ran");
    assert!(read <= 0, "bytes reached the terminal: {read}");
}

/// macOS only: `launchctl submit` asks launchd — over a Mach service the
/// profile does not list — to run a job outside the sandbox.
#[cfg(target_os = "macos")] // asks macOS launchd to run a job under sandbox-exec
#[test]
fn a_build_script_asking_launchd_to_run_a_job_is_denied_by_the_os() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    let layout = layout();
    let outside_dir = outside_dir();
    let marker = outside_dir.path().canonicalize().unwrap().join("job-ran");
    let label = format!("kronn.kt1255.escape.{}", std::process::id());

    let (outcome, inside) = build_under_the_os_sandbox(
        mechanism,
        &layout,
        r#"fn main() {
    std::fs::write(std::env::var("KRONN_TEST_INSIDE").unwrap(), "x").unwrap();
    let status = std::process::Command::new("/bin/launchctl")
        .args([
            "submit",
            "-l",
            &std::env::var("KRONN_TEST_LABEL").unwrap(),
            "--",
            "/usr/bin/touch",
            &std::env::var("KRONN_TEST_MARKER").unwrap(),
        ])
        .status()
        .expect("launchctl starts");
    assert!(status.success(), "launchctl submit refused");
}
"#,
        vec![
            ("KRONN_TEST_LABEL".into(), label.clone().into()),
            ("KRONN_TEST_MARKER".into(), marker.clone().into_os_string()),
        ],
    );
    std::thread::sleep(Duration::from_secs(2));
    let ran = marker.exists();
    // Best effort: never leave a job behind if the sandbox let it through.
    let _ = std::process::Command::new("/bin/launchctl")
        .args(["remove", &label])
        .output();

    assert!(
        !outcome.success,
        "the launchctl submit must fail the build: {outcome:?}"
    );
    assert!(!ran, "launchd ran a job outside the sandbox");
    assert!(inside.exists(), "an ordinary build still ran");
}

// ── Quick Exec validations of a worker's tree (KT-1268) ──────────────────

#[test]
fn a_host_without_a_sandbox_gets_no_confinement_and_provisions_nothing() {
    let layout = layout();
    let lane = WorkerLane::for_worktree(&layout.worktree).unwrap();

    let refusal = Confinement::with_mechanism::<WorkerLane>(&layout.worktree, None).unwrap_err();

    assert!(refusal.contains("never run unconfined"), "{refusal}");
    assert!(refusal.contains("no sandbox"), "{refusal}");
    assert!(
        !lane.cargo_target_dir.exists(),
        "a refused host must not have a lane prepared for it"
    );
}

/// KT-1268 review: Linux names `bwrap` whether or not it is installed (the
/// backend image does not ship it). A launcher that is missing must be refused
/// for that reason, before anything is prepared or started, not surface as a
/// `cargo could not be spawned` of the validation.
#[test]
fn a_sandbox_launcher_that_is_not_installed_is_refused_with_its_name_and_nothing_runs() {
    for mechanism in [Mechanism::Bubblewrap, Mechanism::Seatbelt] {
        let layout = layout();
        let lane = WorkerLane::for_worktree(&layout.worktree).unwrap();
        let missing = "/nonexistent/kronn-sandbox-launcher";

        let refusal = Confinement::with_usable_mechanism::<WorkerLane>(
            &layout.worktree,
            Some(mechanism),
            |m| check_launcher(m, missing),
        )
        .unwrap_err();

        assert!(refusal.contains(missing), "{refusal}");
        assert!(refusal.contains("not installed"), "{refusal}");
        assert!(refusal.contains("never run unconfined"), "{refusal}");
        assert!(
            !refusal.contains("could not be spawned"),
            "the refusal is not a cargo spawn error: {refusal}"
        );
        assert!(
            !lane.cargo_target_dir.exists(),
            "an unusable sandbox must not have a lane prepared for it"
        );
    }
}

#[cfg(unix)] // stands /usr/bin/false in for the bwrap launcher; Windows has no `false` program
#[test]
fn a_sandbox_launcher_that_cannot_apply_its_sandbox_is_refused_with_its_exit_status() {
    let layout = layout();

    let refusal = Confinement::with_usable_mechanism::<WorkerLane>(
        &layout.worktree,
        Some(Mechanism::Bubblewrap),
        |m| check_launcher(m, "/usr/bin/false"),
    )
    .unwrap_err();

    assert!(refusal.contains("exited with"), "{refusal}");
    assert!(refusal.contains("never run unconfined"), "{refusal}");
}

/// A launcher the host accepts yields the confinement; the check is the real
/// profile, so it agrees with whether the OS applies a sandbox from here.
#[test]
fn the_host_mechanism_is_confined_when_the_os_applies_it_and_refused_otherwise() {
    let layout = layout();
    let Some(mechanism) = Mechanism::of_host() else {
        return;
    };
    let outcome = Confinement::with_usable_mechanism::<WorkerLane>(
        &layout.worktree,
        Some(mechanism),
        Mechanism::check_usable,
    );
    if sandbox_can_be_applied(mechanism) {
        assert!(outcome.is_ok(), "{:?}", outcome.err());
    } else {
        let refusal = outcome.unwrap_err();
        assert!(refusal.contains("never run unconfined"), "{refusal}");
    }
}

#[test]
fn a_confinement_wraps_a_command_in_the_lane_profile_with_the_lane_environment() {
    let layout = layout();
    let lane = WorkerLane::for_worktree(&layout.worktree).unwrap();
    for mechanism in [Mechanism::Seatbelt, Mechanism::Bubblewrap] {
        let confinement =
            Confinement::with_mechanism::<WorkerLane>(&layout.worktree, Some(mechanism)).unwrap();
        assert_eq!(confinement.policy(), &SandboxPolicy::for_lane(&lane));

        let mut command = probe("cargo", &["test", "--no-run"], &layout.worktree);
        command.env = vec![("CARGO_TARGET_DIR".into(), "/explicit/target".into())];
        let wrapped = confinement.wrap(&command).unwrap();

        // The command is the sandbox mechanism's argument, never a program of its own.
        match mechanism {
            Mechanism::Seatbelt => {
                assert_eq!(wrapped.program, SEATBELT_LAUNCHER);
                assert!(wrapped.args[1].contains("(deny default)"), "{wrapped:?}");
            }
            Mechanism::Bubblewrap => {
                assert_eq!(wrapped.program, BUBBLEWRAP_LAUNCHER);
                assert!(wrapped.args.contains(&"--unshare-net".to_string()));
            }
        }
        assert_eq!(
            &wrapped.args[wrapped.args.len() - 3..],
            ["cargo", "test", "--no-run"]
        );
        assert_eq!(wrapped.cwd, layout.worktree);

        let value = |name: &str| -> Vec<OsString> {
            wrapped
                .env
                .iter()
                .filter(|(set, _)| set == name)
                .map(|(_, value)| value.clone())
                .collect()
        };
        // The lane's own environment is there, below what the probe sets.
        assert_eq!(
            value("CARGO_TARGET_DIR"),
            vec![OsString::from("/explicit/target")]
        );
        assert_eq!(value("CARGO_NET_OFFLINE"), vec![OsString::from("true")]);
        assert_eq!(
            value("KRONN_DATA_DIR"),
            vec![lane.data_dir.clone().into_os_string()]
        );
        // And the only scratch space is the lane's.
        assert_eq!(
            value("TMPDIR"),
            vec![real_path(&lane.tmp_dir()).into_os_string()]
        );
    }
}

/// `binary argv` validated as a Quick Exec spec rooted at `cwd`.
fn quick_spec(
    binary: &str,
    argv: &[&str],
    cwd: &Path,
    timeout_secs: u64,
) -> crate::core::quick_exec::ValidatedSpec {
    crate::core::quick_exec::validate(
        &crate::core::quick_exec::QuickExecSpec {
            binary: binary.into(),
            argv: argv.iter().map(|arg| arg.to_string()).collect(),
            cwd: cwd.to_path_buf(),
            timeout_secs: Some(timeout_secs),
            stdin: None,
            summariser: crate::core::quick_exec::Summariser::Generic,
        },
        &[cwd.to_path_buf()],
    )
    .unwrap()
}

fn run_confined_blocking(
    spec: &crate::core::quick_exec::ValidatedSpec,
    confinement: &Confinement,
) -> crate::core::quick_exec::QuickExecResult {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(crate::core::quick_exec::run_confined(
            spec,
            None,
            &CancellationToken::new(),
            confinement,
            crate::core::background_priority::Priority::Normal,
        ))
        .unwrap()
}

/// A crate at the root of the layout's worktree whose build script is
/// `build_rs`, built as a Quick Exec validation under the real OS sandbox.
fn validate_under_the_os_sandbox(
    mechanism: Mechanism,
    layout: &Layout,
    build_rs: &str,
) -> crate::core::quick_exec::QuickExecResult {
    let root = &layout.worktree;
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"escape\"\nversion = \"0.0.0\"\nedition = \"2021\"\nbuild = \"build.rs\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src").join("lib.rs"), "").unwrap();
    std::fs::write(root.join("build.rs"), build_rs).unwrap();

    let confinement = Confinement::with_mechanism::<WorkerLane>(root, Some(mechanism)).unwrap();
    run_confined_blocking(
        &quick_spec("cargo", &["build", "--offline"], root, 300),
        &confinement,
    )
}

#[test]
fn a_validation_build_script_writing_outside_the_lane_is_denied_by_the_os() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    let layout = layout();
    let outside_dir = outside_dir();
    let outside = outside_dir
        .path()
        .canonicalize()
        .unwrap()
        .join("escaped.txt");
    let inside = layout.worktree.join("inside.txt");

    let result = validate_under_the_os_sandbox(
        mechanism,
        &layout,
        &format!(
            "fn main() {{\n    std::fs::write({inside:?}, \"x\").unwrap();\n    \
             std::fs::write({outside:?}, \"x\").expect(\"write outside the lane\");\n}}\n"
        ),
    );

    assert!(!result.status.is_success(), "{result:?}");
    assert!(!outside.exists(), "the escape reached the host's disk");
    assert!(
        inside.exists(),
        "the validation ran and wrote inside its lane"
    );
}

#[test]
fn a_validation_build_script_connecting_to_loopback_is_denied_by_the_os() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let layout = layout();
    let inside = layout.worktree.join("inside.txt");

    let result = validate_under_the_os_sandbox(
        mechanism,
        &layout,
        &format!(
            "fn main() {{\n    std::fs::write({inside:?}, \"x\").unwrap();\n    \
             std::net::TcpStream::connect(\"127.0.0.1:{port}\").expect(\"loopback\");\n}}\n"
        ),
    );

    assert!(!result.status.is_success(), "{result:?}");
    assert!(inside.exists(), "the validation ran inside its lane");
    assert!(
        listener.accept().is_err(),
        "the connection reached the local service"
    );
}

#[test]
fn an_ordinary_validation_build_passes_under_the_os_sandbox() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    let layout = layout();

    let result = validate_under_the_os_sandbox(
        mechanism,
        &layout,
        "fn main() {\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    \
         std::fs::write(std::path::Path::new(&out).join(\"generated.rs\"), \"\").unwrap();\n}\n",
    );

    assert!(result.status.is_success(), "{result:?}");
    let lane = WorkerLane::for_worktree(&layout.worktree).unwrap();
    assert!(
        lane.cargo_target_dir.join("debug").exists(),
        "the artifacts landed in the lane's target"
    );
}

/// A timeout ends a confined command promptly and reports it as a timeout.
#[test]
fn a_confined_validation_that_times_out_is_reported_timed_out() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    let layout = layout();
    let confinement =
        Confinement::with_mechanism::<WorkerLane>(&layout.worktree, Some(mechanism)).unwrap();

    let started = std::time::Instant::now();
    let result = run_confined_blocking(
        &quick_spec("sleep", &["30"], &layout.worktree, 1),
        &confinement,
    );

    assert_eq!(
        result.status,
        crate::core::quick_exec::QuickExecStatus::TimedOut,
        "{result:?}"
    );
    assert!(started.elapsed() < Duration::from_secs(20), "{result:?}");
}

/// KT-1266: the frontend smoke check executes the worker-authored
/// `vite.config.ts` (vitest loads it), so it runs through the sandboxed
/// runner. Under the deny-default profile it must still be able to load that
/// config — otherwise every lane's frontend would read as unavailable.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn vitest_loads_the_worker_config_under_the_os_sandbox() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    let installed = Path::new(crate::BACKEND_DIR)
        .join("..")
        .join("frontend")
        .join("node_modules");
    if !installed.join(".bin").join("vitest").exists() {
        eprintln!("skipped: no installed frontend/node_modules to run vitest from");
        return;
    }
    let layout = layout();
    // The main checkout the lane reuses dependencies from.
    let repo = layout.worktree.ancestors().nth(3).unwrap().to_path_buf();
    std::fs::create_dir_all(repo.join("frontend")).unwrap();
    std::os::unix::fs::symlink(
        installed.canonicalize().unwrap(),
        repo.join("frontend").join("node_modules"),
    )
    .unwrap();
    let frontend = layout.worktree.join("frontend");
    std::fs::create_dir_all(&frontend).unwrap();
    std::fs::write(frontend.join("package.json"), r#"{"type":"module"}"#).unwrap();
    // What a worker may write: a config that imports and runs code.
    std::fs::write(
        frontend.join("vite.config.ts"),
        "import { defineConfig } from 'vitest/config';\n\
         const marker: string = 'loaded';\n\
         export default defineConfig({ test: { name: marker } });\n",
    )
    .unwrap();

    let (lane, provisioned) =
        crate::core::task_worker_env::prepare_launch(&layout.worktree).unwrap();
    let env: Vec<(String, OsString)> = lane
        .env(&provisioned)
        .into_iter()
        .map(|(name, value)| (name.to_string(), value))
        .collect();
    let runner = SandboxedProbeRunner::new(
        Ok(SandboxPolicy::for_lane(&lane)),
        Some(mechanism),
        Arc::new(ProcessProbeRunner),
    );

    let capability =
        crate::core::task_worker_env::check_frontend(&lane, &provisioned, &env, &runner);

    assert!(
        capability.available,
        "vitest must load its config under the profile: {}",
        capability.reason
    );
}

#[test]
fn a_confined_command_with_the_docker_socket_gets_it_as_docker_host() {
    let layout = layout();
    let mut policy = policy_of(&layout);
    policy.docker_socket = Some(PathBuf::from("/tmp/x/docker.sock"));
    let confined = confine(
        Mechanism::Seatbelt,
        &policy,
        &probe("make", &["iso-deps"], &layout.worktree),
    )
    .unwrap();
    let host: Vec<_> = confined
        .env
        .iter()
        .filter(|(name, _)| name == "DOCKER_HOST")
        .collect();
    assert_eq!(host.len(), 1, "{:?}", confined.env);
    assert_eq!(host[0].1, OsString::from("unix:///tmp/x/docker.sock"));
}

/// The live proof: under the real OS sandbox a Unix socket stands for Docker's.
/// Refused without the allowance, reached with it.
#[cfg(unix)] // binds a unix domain socket and reaches it with /usr/bin/python3 under the OS sandbox
#[test]
fn the_os_sandbox_reaches_the_docker_socket_only_when_the_policy_opens_it() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    if !Path::new("/usr/bin/python3").exists() {
        return crate::core::cmd::skip_without_real_sandbox("/usr/bin/python3 is not installed");
    }
    let dir = tempfile::Builder::new()
        .prefix("kt1433")
        .tempdir_in("/tmp")
        .unwrap();
    let socket = dir.path().join("d.sock");
    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    listener.set_nonblocking(true).unwrap();
    let layout = layout();
    let connect = probe(
        "/usr/bin/python3",
        &[
            "-c",
            "import socket,sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1])",
            socket.to_str().unwrap(),
        ],
        &layout.worktree,
    );
    let run = |docker_socket: Option<PathBuf>| {
        let mut policy = policy_of(&layout);
        policy.docker_socket = docker_socket;
        SandboxedProbeRunner::new(Ok(policy), Some(mechanism), Arc::new(ProcessProbeRunner))
            .run(&connect)
    };

    let closed = run(None);
    assert!(
        !closed.success,
        "the socket must stay closed by default: {closed:?}"
    );
    assert!(
        listener.accept().is_err(),
        "the default policy reached the socket"
    );

    let open = run(Some(socket.clone()));
    assert!(
        open.success,
        "the opened socket must be reachable: {open:?}"
    );
    assert!(listener.accept().is_ok(), "the connection never arrived");
}

// ── KT-1745: the worktree's `.git` pointer is read-only to the worker ────

#[test]
fn the_worktrees_git_pointer_is_denied_to_a_confined_command() {
    let layout = layout();
    std::fs::write(layout.worktree.join(".git"), "gitdir: /registered\n").unwrap();
    let policy = policy_of(&layout);
    let pointer = layout.worktree.canonicalize().unwrap().join(".git");
    assert_eq!(policy.read_only, vec![layout.worktree.join(".git")]);
    let command = probe("true", &[], &layout.worktree);

    // Seatbelt: a write deny on the file, after every allow so it wins.
    let seatbelt = confine(Mechanism::Seatbelt, &policy, &command).unwrap();
    let profile = &seatbelt.args[1];
    let deny = format!(
        "(deny file-write*\n  (literal {})\n)",
        seatbelt_literal(&pointer).unwrap()
    );
    let at = profile.find(&deny).unwrap_or_else(|| panic!("{profile}"));
    assert!(at > profile.find("(allow file-write*").unwrap());

    // Bubblewrap: bound read-only over itself, before the namespace flags.
    let bwrap = confine(Mechanism::Bubblewrap, &policy, &command)
        .unwrap()
        .args;
    let text = pointer.to_string_lossy().into_owned();
    let bind = bwrap
        .windows(3)
        .position(|w| w[0] == "--ro-bind" && w[1] == text && w[2] == text)
        .expect("the pointer is bound read-only");
    assert!(bind < bwrap.iter().position(|a| a == "--unshare-net").unwrap());
}

#[test]
fn a_confined_command_cannot_rewrite_or_replace_the_git_pointer() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    let layout = layout();
    let pointer = layout.worktree.join(".git");
    std::fs::write(&pointer, "gitdir: /registered\n").unwrap();
    let run = |script: &str| {
        let command = probe("sh", &["-c", script], &layout.worktree);
        SandboxedProbeRunner::new(
            Ok(policy_of(&layout)),
            Some(mechanism),
            Arc::new(ProcessProbeRunner),
        )
        .run(&command)
    };

    assert!(!run("echo 'gitdir: /evil' > .git").success);
    assert!(!run("rm -f .git && echo 'gitdir: /evil' > .git").success);
    assert!(!run("mv .git .git.bak").success);
    assert_eq!(
        std::fs::read_to_string(&pointer).unwrap(),
        "gitdir: /registered\n"
    );
    // The rest of the worktree stays writable.
    assert!(run("echo ok > other.txt").success);
    assert!(layout.worktree.join("other.txt").exists());
}

// ── KT-1745 round 4: nested `.git` — only the repositories that exist ────

#[test]
fn only_the_nested_repositories_that_exist_are_denied_not_every_git_path() {
    let layout = layout();
    std::fs::write(layout.worktree.join(".git"), "gitdir: /registered\n").unwrap();
    std::fs::create_dir_all(layout.worktree.join("lib/.git")).unwrap();
    let policy = policy_of(&layout);
    let command = probe("true", &[], &layout.worktree);
    let seatbelt = confine(Mechanism::Seatbelt, &policy, &command).unwrap();
    let profile = &seatbelt.args[1];
    let root = layout.worktree.canonicalize().unwrap();
    let denies = |parent: &Path| {
        profile.contains(&format!(
            "^{}/\\.[gG][iI][tT](/.*)?$",
            seatbelt_regex_escape(parent).unwrap()
        ))
    };
    assert!(denies(&root), "{profile}");
    assert!(denies(&root.join("lib")), "{profile}");
    // A repository the worker may create (`git init vendor/pkg`, a Composer
    // source install, terraform git modules) is not matched by any deny: no
    // `any depth` rule is left.
    assert!(!denies(&root.join("vendor/pkg")), "{profile}");
    assert!(!profile.contains("(.*/)?"), "{profile}");
}

#[test]
fn a_confined_command_can_create_a_nested_repository_but_not_rewrite_an_existing_one() {
    let Some(mechanism) = live_mechanism() else {
        return;
    };
    let layout = layout();
    std::fs::write(layout.worktree.join(".git"), "gitdir: /registered\n").unwrap();
    std::fs::create_dir_all(layout.worktree.join("lib/.git")).unwrap();
    std::fs::write(layout.worktree.join("lib/.git/config"), "[core]\n").unwrap();
    let run = |script: &str| {
        let command = probe("sh", &["-c", script], &layout.worktree);
        SandboxedProbeRunner::new(
            Ok(policy_of(&layout)),
            Some(mechanism),
            Arc::new(ProcessProbeRunner),
        )
        .run(&command)
    };
    // What `git init vendor/pkg` does: make the directory, then `.git` in it.
    assert!(run(
        "mkdir -p vendor/pkg/.git/objects && echo 'ref: refs/heads/main' > vendor/pkg/.git/HEAD"
    )
    .success);
    assert!(layout.worktree.join("vendor/pkg/.git/HEAD").exists());
    // An existing nested repository's configuration stays the registered one.
    assert!(!run("echo '[filter w]' >> lib/.git/config").success);
    assert_eq!(
        std::fs::read_to_string(layout.worktree.join("lib/.git/config")).unwrap(),
        "[core]\n"
    );
}

/// KT-2131 — the worker swaps the lane's temp dir, or its lane target, for a
/// link to a directory of the user's: the next sandbox never grants it.
#[cfg(unix)] // creates symlinks through std::os::unix
#[test]
fn a_lane_root_swapped_for_a_link_is_never_granted() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().canonicalize().unwrap();
    let worktree = repo.join(".kronn/worktrees/task-kt-2131");
    std::fs::create_dir_all(&worktree).unwrap();
    let lane = WorkerLane::for_worktree(&worktree).unwrap();
    let home = repo.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&lane.cargo_target_dir).unwrap();
    std::os::unix::fs::symlink(&home, lane.tmp_dir()).unwrap();

    let policy = SandboxPolicy::for_lane(&lane);

    assert!(!writable_of(&policy).contains(&real_path(&home)));
    assert!(temp_dir_of(&policy).is_err());

    std::fs::remove_file(lane.tmp_dir()).unwrap();
    std::fs::remove_dir_all(&lane.cargo_target_dir).unwrap();
    std::os::unix::fs::symlink(&home, &lane.cargo_target_dir).unwrap();
    let policy = SandboxPolicy::for_lane(&lane);
    assert!(!writable_of(&policy).contains(&real_path(&home)));
    assert!(temp_dir_of(&policy).is_err());
    assert!(std::fs::symlink_metadata(home.join(".kronn-tmp")).is_err());
}

/// The types `source` implements `SandboxLane` for. A macro that writes the
/// `impl`, or the trait renamed by `use … as`, is not seen: a help for the
/// review, not a proof.
fn lanes_described_in(source: &str) -> Vec<String> {
    struct Lanes(Vec<String>);
    impl<'ast> syn::visit::Visit<'ast> for Lanes {
        fn visit_item_impl(&mut self, item: &'ast syn::ItemImpl) {
            let last = |path: &syn::Path| path.segments.last().unwrap().ident.to_string();
            if item
                .trait_
                .as_ref()
                .is_some_and(|(path, _)| last(path) == "SandboxLane")
            {
                self.0.push(match &*item.self_ty {
                    syn::Type::Path(ty) => last(&ty.path),
                    _ => "a type without a name".to_string(),
                });
            }
            syn::visit::visit_item_impl(self, item);
        }
    }
    let mut lanes = Lanes(Vec::new());
    syn::visit::Visit::visit_file(&mut lanes, &syn::parse_file(source).unwrap());
    lanes.0
}

/// The sandbox opens to writes the directories a lane answers: no code but
/// `WorkerLane` answers for one.
#[test]
fn only_the_worker_lane_describes_a_lane() {
    let sample = "// impl SandboxLane for Comment {}\nmod inner {\n    impl\n        \
                  crate::sandbox::SandboxLane\n    for\n        Other {}\n}\n";
    assert_eq!(lanes_described_in(sample), ["Other"]);

    let mut found = Vec::new();
    for entry in walkdir::WalkDir::new(Path::new(crate::BACKEND_DIR).join("src"))
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "rs"))
    {
        let source = std::fs::read_to_string(entry.path()).unwrap();
        if source.contains("SandboxLane") {
            let file = entry.file_name().to_string_lossy().into_owned();
            found.extend(
                lanes_described_in(&source)
                    .into_iter()
                    .map(|lane| (file.clone(), lane)),
            );
        }
    }
    assert_eq!(
        found,
        [("task_worker_env.rs".to_string(), "WorkerLane".to_string())]
    );
}
