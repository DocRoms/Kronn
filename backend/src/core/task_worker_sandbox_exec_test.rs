use crate::core::background_priority::Priority;
use crate::core::child_env::ChildRoute;
use crate::core::task_worker_env::sandbox_test_support::*;
use crate::core::task_worker_env::{
    ProbeCommand, ProbeOutcome, ProbeRunner, ProcessProbeRunner, Provisioned, WorkerLane,
};
use crate::core::task_worker_sandbox::*;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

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

/// The lane's own variables never replace the ones the MCP bridge reads, with
/// the lane's Cargo home and without it.
#[test]
fn a_lane_never_overrides_the_mcp_bridge_variables() {
    let layout = layout();
    let lane = WorkerLane::for_worktree(&layout.worktree).unwrap();
    for cargo_home_ready in [false, true] {
        let env = lane.env(&Provisioned {
            cargo_home_ready,
            ..provisioned()
        });
        assert_eq!(
            env.iter().any(|(name, _)| *name == "CARGO_HOME"),
            cargo_home_ready
        );
        for (name, _) in &env {
            assert!(
                !crate::acp::bridge_env::PLAIN.contains(name)
                    && !crate::acp::bridge_env::SECRET.contains(name),
                "the lane must never override the MCP bridge's {name}"
            );
        }
    }
}
