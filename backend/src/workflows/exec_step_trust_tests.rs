//! KT-1492 — a line a trust level approved runs under the level's sandbox (the
//! Kronn data directory closed to it); with no sandbox on the host, or the vault
//! protection turned off, it runs as it would for a human.

use super::*;
use crate::core::task_worker_sandbox::Mechanism;
use crate::core::trust_sandbox::set_test_unavailable;
use serial_test::serial;

fn step(command: &str, args: &[&str], by_trust: bool) -> WorkflowStep {
    WorkflowStep {
        name: "list".into(),
        step_type: StepType::Exec,
        exec_command: Some(command.into()),
        exec_args: args.iter().map(|arg| arg.to_string()).collect(),
        exec_unmodelled_args_approved: by_trust.then_some(true),
        exec_approved_by_trust: by_trust.then_some(true),
        ..Default::default()
    }
}

#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
#[serial]
fn only_a_step_a_level_approved_is_wrapped_in_the_sandbox() {
    let args = vec!["s3".to_string(), "ls".to_string()];
    let (program, launch) =
        confined_for_level(&step("aws", &["s3", "ls"], false), "aws", &args).unwrap();
    assert_eq!((program.as_str(), &launch), ("aws", &args));

    let (program, launch) =
        confined_for_level(&step("aws", &["s3", "ls"], true), "aws", &args).unwrap();
    assert_eq!(program, Mechanism::of_host().unwrap().launcher());
    assert_eq!(&launch[launch.len() - 3..], ["aws", "s3", "ls"]);
    assert!(launch.len() > 3, "the sandbox's own arguments come first");
}

/// KT-2295 — an Exec step and a Quick Exec line a level approved lose the
/// container and VM runtimes, always: no project setting reopens them (the
/// wrap reads none), unlike a validation's.
#[cfg(unix)] // the sandbox is sandbox-exec or bwrap: Windows has neither
#[test]
#[serial]
fn a_level_approved_step_or_quick_exec_line_never_reaches_a_runtime_socket() {
    use crate::core::trust_sandbox::{
        bubblewrap_args_closing, protected_dirs, runtime_channels, seatbelt_profile_closing,
    };
    let args = vec!["s3".to_string()];
    let (_, step_launch) = confined_for_level(&step("aws", &["s3"], true), "aws", &args).unwrap();
    let (_, line_launch) =
        confined_quick_exec_line(&step("aws", &["s3"], true), "aws", &args).unwrap();
    let closed = match Mechanism::of_host().unwrap() {
        Mechanism::Seatbelt => vec![
            "-p".to_string(),
            seatbelt_profile_closing(&protected_dirs(), &runtime_channels()).unwrap(),
        ],
        Mechanism::Bubblewrap => {
            bubblewrap_args_closing(&protected_dirs(), &runtime_channels()).unwrap()
        }
    };
    for launch in [&step_launch, &line_launch] {
        assert_eq!(launch[..closed.len()], closed[..]);
        assert_eq!(&launch[closed.len()..], ["aws", "s3"]);
    }
    if Mechanism::of_host() == Some(Mechanism::Seatbelt) {
        assert!(
            step_launch[1].contains("(remote unix-socket (path-literal \"/var/run/docker.sock\"))")
        );
    }
}

fn run_touch(marker: &std::path::Path, dir: &std::path::Path) -> StepOutcome {
    let step = step("touch", &[marker.to_str().unwrap()], true);
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(execute_exec_step(
            &step,
            &["touch".to_string()],
            dir.to_str().unwrap(),
            &TemplateContext::new(),
        ))
}

/// A host with no sandbox does not refuse a level's line: it runs, without the
/// vault protection (the level was raised knowing it).
#[test]
fn a_level_approved_step_runs_unconfined_when_the_host_has_no_sandbox() {
    crate::core::test_mode::in_own_process(
        module_path!(),
        "a_level_approved_step_runs_unconfined_when_the_host_has_no_sandbox",
        || {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("ran");
            set_test_unavailable(Some("no sandbox here"));
            let (program, _) = confined_for_level(&step("touch", &[], true), "touch", &[]).unwrap();
            let result = run_touch(&marker, dir.path());
            set_test_unavailable(None);
            assert_eq!(program, "touch", "no launcher: nothing to wrap it in");
            assert_eq!(
                result.result.status,
                RunStatus::Success,
                "{}",
                result.result.output
            );
            assert!(marker.exists(), "the step did not run");
        },
    );
}

/// KT-2212 (N-1) — a saved Quick Exec line a level approved fails closed at the
/// spawn itself when no sandbox is active there, whatever let it through the
/// earlier checks; the same line as an ordinary step keeps KT-1492 (it runs),
/// and a human's Quick Exec line is not concerned.
#[test]
fn a_level_approved_quick_exec_line_is_refused_at_the_spawn_without_a_sandbox() {
    crate::core::test_mode::in_own_process(
        module_path!(),
        "a_level_approved_quick_exec_line_is_refused_at_the_spawn_without_a_sandbox",
        || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let run_line = |marker: &std::path::Path, dir: &std::path::Path, by_trust: bool| {
                let step = step("touch", &[marker.to_str().unwrap()], by_trust);
                runtime.block_on(execute_quick_exec_line(
                    &step,
                    &["touch".to_string()],
                    dir.to_str().unwrap(),
                    &TemplateContext::new(),
                    MAX_COLLECT_OUTPUT_BYTES,
                    None,
                    Priority::Background,
                ))
            };
            for unprotected in ["no sandbox here", "setting off"] {
                let dir = tempfile::tempdir().unwrap();
                let refused = dir.path().join("refused");
                let step_marker = dir.path().join("step");
                let human_marker = dir.path().join("human");
                if unprotected == "setting off" {
                    crate::core::trust_sandbox::set_protect_vault(false);
                } else {
                    set_test_unavailable(Some(unprotected));
                }
                let direct = confined_quick_exec_line(&step("touch", &[], true), "touch", &[]);
                let by_level = run_line(&refused, dir.path(), true);
                let as_step = run_touch(&step_marker, dir.path());
                let by_human = run_line(&human_marker, dir.path(), false);
                set_test_unavailable(None);
                crate::core::trust_sandbox::set_protect_vault(true);

                let refusal = direct.expect_err(unprotected);
                assert!(refusal.contains("none is active at launch"), "{refusal}");
                assert_eq!(by_level.result.status, RunStatus::Failed, "{unprotected}");
                assert!(
                    by_level.result.output.contains("vault sandbox"),
                    "{unprotected}: {}",
                    by_level.result.output
                );
                assert!(!refused.exists(), "{unprotected}: the line was started");
                assert_eq!(as_step.result.status, RunStatus::Success, "{unprotected}");
                assert!(step_marker.exists(), "{unprotected}: KT-1492 step changed");
                assert_eq!(by_human.result.status, RunStatus::Success, "{unprotected}");
                assert!(
                    human_marker.exists(),
                    "{unprotected}: a human's line refused"
                );
            }
            // With a sandbox, the Quick Exec line is wrapped exactly as a step is.
            let args = vec!["s3".to_string()];
            let wrapped =
                confined_quick_exec_line(&step("aws", &["s3"], true), "aws", &args).unwrap();
            assert_eq!(
                wrapped,
                confined_for_level(&step("aws", &["s3"], true), "aws", &args).unwrap()
            );
            assert_ne!(wrapped.0, "aws");
        },
    );
}

/// "Protect the Kronn vault from agents" off: the owner's choice, the line runs
/// as it would for a human.
#[test]
fn a_level_approved_step_runs_unconfined_when_the_vault_protection_is_off() {
    crate::core::test_mode::in_own_process(
        module_path!(),
        "a_level_approved_step_runs_unconfined_when_the_vault_protection_is_off",
        || {
            let dir = tempfile::tempdir().unwrap();
            let marker = dir.path().join("ran");
            crate::core::trust_sandbox::set_protect_vault(false);
            let (program, launch) =
                confined_for_level(&step("touch", &[], true), "touch", &[]).unwrap();
            let result = run_touch(&marker, dir.path());
            crate::core::trust_sandbox::set_protect_vault(true);
            assert_eq!((program.as_str(), launch.len()), ("touch", 0));
            assert_eq!(
                result.result.status,
                RunStatus::Success,
                "{}",
                result.result.output
            );
            assert!(marker.exists());
        },
    );
}

/// The line reads Kronn's key from inside the sandbox: it cannot. Applied for
/// real where the host allows it; skipped where a sandbox cannot be nested.
#[tokio::test]
#[serial]
async fn a_level_approved_step_cannot_read_the_encryption_key() {
    if let Err(reason) = Mechanism::usable_on_host() {
        let missing = format!("no sandbox can be applied here ({reason})");
        return crate::core::cmd::skip_without_real_sandbox(&missing);
    }
    let data = tempfile::tempdir().unwrap();
    std::fs::write(data.path().join("encryption_key"), "TOPSECRET").unwrap();
    crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    let key = data.path().join("encryption_key");
    let key = key.to_str().unwrap();
    let work = tempfile::tempdir().unwrap();
    let allow = ["cat".to_string()];

    let control = execute_exec_step(
        &step("cat", &[key], false),
        &allow,
        work.path().to_str().unwrap(),
        &TemplateContext::new(),
    )
    .await;
    assert!(
        control.result.output.contains("TOPSECRET"),
        "control: a human-approved step reads it: {}",
        control.result.output
    );
    // Control: the sandbox starts the line, which reads a file outside the data dir.
    let readme = work.path().join("README");
    std::fs::write(&readme, "kronn-control-read").unwrap();
    let started = execute_exec_step(
        &step("cat", &[readme.to_str().unwrap()], true),
        &allow,
        work.path().to_str().unwrap(),
        &TemplateContext::new(),
    )
    .await;
    assert!(
        started.result.output.contains("kronn-control-read"),
        "control: a level-approved step runs in its sandbox: {}",
        started.result.output
    );

    let confined = execute_exec_step(
        &step("cat", &[key], true),
        &allow,
        work.path().to_str().unwrap(),
        &TemplateContext::new(),
    )
    .await;
    assert!(
        !confined.result.output.contains("TOPSECRET"),
        "the sandbox leaked the key: {}",
        confined.result.output
    );
    assert_eq!(confined.result.status, RunStatus::Failed);
}
