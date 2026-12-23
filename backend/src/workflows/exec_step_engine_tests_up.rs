//! Tests of `workflows::exec_step` that need a higher layer.
use super::*;

#[path = "exec_step_engine_tests_fixture.rs"]
mod fixture;
use fixture::{exec_step, run_dir};

/// KT-1570 — a collector keeps the historical suffix and writes nothing:
/// a `Lines` item must never carry a marker naming a local path.
#[tokio::test]
async fn a_cut_collector_output_keeps_the_old_suffix_and_no_file() {
    let mut step = exec_step("source", Some("cat"), vec![], Some(30));
    step.exec_stdin = Some("line\n".repeat(250_000));
    let work = tempfile::tempdir().unwrap();
    let (_artifacts_base, artifacts) = run_dir();
    let mut ctx = TemplateContext::new();
    ctx.set_builtin("run.artifacts_dir", artifacts.as_path().to_string_lossy());
    let outcome = execute_exec_step_with_output_limit(
        &step,
        &["cat".into()],
        work.path().to_str().unwrap(),
        &ctx,
        MAX_COLLECT_OUTPUT_BYTES,
        None,
    )
    .await;
    assert_eq!(outcome.result.status, RunStatus::Success);
    assert!(!outcome.result.output.contains(TRUNCATION_MARKER_PREFIX));
    assert!(!outcome.result.output.contains("WARNING"));
    ctx.set_step_output("source", &outcome.result.output);
    let data = ctx.resolve_value("steps.source.data").unwrap();
    assert_eq!(data["stdout_truncated"], true);
    assert_eq!(data["stdout_file"], serde_json::Value::Null);
    let lines = crate::workflows::collect_api_data_step::quick_exec_value(
        &data,
        crate::models::CollectQuickExecOutputFormat::Lines,
    )
    .unwrap();
    let lines = lines.as_array().unwrap();
    assert_eq!(
        lines.last().unwrap(),
        "[... output tronqué — limite 1024 KB ...]"
    );
    let artifacts_dir = artifacts.as_path().to_string_lossy().into_owned();
    assert!(lines
        .iter()
        .all(|line| !line.as_str().unwrap().contains(&artifacts_dir)));
    assert!(!artifacts.as_path().join(FULL_OUTPUT_DIR).exists());
}

/// KT-1138: the readiness verdict reports exactly the refusal the
/// executor gives before spawning, on the main and the setup line.
#[tokio::test]
async fn readiness_reports_the_executor_s_static_refusals() {
    let allow = vec!["git".to_string(), "echo".to_string()];
    let mut main = exec_step(
        "push",
        Some("git"),
        vec!["push", "--force-with-lease"],
        None,
    );
    let mut setup = exec_step("prep", Some("echo"), vec!["ok"], None);
    setup.exec_setup_command = Some("git".into());
    setup.exec_setup_args = vec!["push".into(), "-f".into()];
    let mut templated = exec_step("later", Some("git"), vec!["push", "{{mode}}"], None);
    templated.exec_unmodelled_args_approved = Some(true);
    let work = tempfile::tempdir().unwrap();
    for (step, phase) in [(&mut main, "main"), (&mut setup, "setup")] {
        let outcome = execute_exec_step(
            step,
            &allow,
            work.path().to_str().unwrap(),
            &TemplateContext::new(),
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed);
        let mut wf: Workflow = serde_json::from_value(serde_json::json!({
            "id": "w", "name": "w", "project_id": null, "trigger": {"type": "Manual"},
            "steps": [], "actions": [],
            "safety": {"sandbox": false, "max_files": null, "max_lines": null, "require_approval": false},
            "enabled": true, "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        wf.exec_allowlist = allow.clone();
        wf.steps = vec![step.clone()];
        let verdict = crate::workflows::readiness::assess(&wf, &Default::default());
        assert!(!verdict.ready, "{phase}");
        let blocker = &verdict.blockers[0];
        assert_eq!(blocker.phase.as_deref(), Some(phase));
        assert_eq!(blocker.message, outcome.result.output, "{phase}");
    }
    // A template is decided by the run once rendered, not guessed here.
    assert!(static_refusals(&templated, &allow).is_empty());
}
