//! KT-2175 — a step whose error its own `on_result` rule routes is stored as
//! Routed, not Failed; an error no honoured rule routes stays Failed.

use super::*;

fn exiting(name: &str, code: u8, rules: Vec<StepConditionRule>) -> WorkflowStep {
    let exit = format!("exit {code}");
    let mut step = exec_step(name, "sh", &["-c", &exit]);
    step.on_result = rules;
    step
}

fn on_exit(code: u8, action: ConditionAction) -> StepConditionRule {
    StepConditionRule {
        contains: format!("exit_{code}"),
        action,
    }
}

fn goto(step_name: &str, max_iterations: Option<u32>) -> ConditionAction {
    ConditionAction::Goto {
        step_name: step_name.into(),
        max_iterations,
    }
}

async fn run_steps(id: &str, steps: Vec<WorkflowStep>) -> WorkflowRun {
    let (state, tokens, agents) = test_state_and_configs();
    let repo = tempfile::TempDir::new().unwrap();
    let project_id = format!("proj-{id}");
    insert_project_at(&state, &project_id, repo.path()).await;
    let mut workflow = make_workflow_with_artifacts(Default::default());
    workflow.id = format!("wf-{id}");
    workflow.project_id = Some(project_id.clone());
    workflow.exec_allowlist = vec!["sh".into()];
    workflow.steps = steps;
    let mut run = pending_run(&format!("run-{id}"), &workflow.id);
    run.project_id = Some(project_id);
    insert_wf_and_run(&state, &workflow, &run).await;
    execute_run(
        state.clone(),
        &workflow,
        &mut run,
        &tokens,
        &agents,
        None,
        None,
        None,
    )
    .await
    .expect("run");
    let run_id = run.id.clone();
    // What the run page reads back, not only the in-memory run.
    state
        .db
        .with_conn(move |conn| crate::db::workflows::get_run(conn, &run_id))
        .await
        .unwrap()
        .expect("stored run")
}

fn statuses(run: &WorkflowRun) -> Vec<(&str, RunStatus)> {
    run.step_results
        .iter()
        .map(|r| (r.step_name.as_str(), r.status.clone()))
        .collect()
}

#[cfg(unix)] // the step runs `sh -c "exit N"`, and Windows has no sh
#[tokio::test]
async fn an_exit_its_rule_routes_is_stored_routed_and_the_run_succeeds() {
    let run = run_steps(
        "routed-goto",
        vec![
            exiting(
                "file_queue",
                3,
                vec![on_exit(3, goto("index_passes", None))],
            ),
            exiting("review", 0, vec![]),
            exiting("index_passes", 0, vec![]),
        ],
    )
    .await;
    assert_eq!(
        statuses(&run),
        vec![
            ("file_queue", RunStatus::Routed),
            ("index_passes", RunStatus::Success)
        ]
    );
    assert_eq!(
        run.step_results[0].condition_result.as_deref(),
        Some("Goto:index_passes")
    );
    assert_eq!(run.status, RunStatus::Success);
}

#[cfg(unix)] // the step runs `sh -c "exit N"`, and Windows has no sh
#[tokio::test]
async fn a_skip_rule_routes_the_exit_too() {
    let run = run_steps(
        "routed-skip",
        vec![
            exiting("check", 5, vec![on_exit(5, ConditionAction::Skip)]),
            exiting("work", 0, vec![]),
            exiting("after", 0, vec![]),
        ],
    )
    .await;
    assert_eq!(
        statuses(&run),
        vec![("check", RunStatus::Routed), ("after", RunStatus::Success)]
    );
    assert_eq!(run.status, RunStatus::Success);
}

#[cfg(unix)] // the step runs `sh -c "exit N"`, and Windows has no sh
#[tokio::test]
async fn an_exit_no_rule_matches_or_a_stop_stays_failed() {
    let unmatched = run_steps(
        "unmatched",
        vec![
            exiting("file_queue", 4, vec![on_exit(3, goto("after", None))]),
            exiting("after", 0, vec![]),
        ],
    )
    .await;
    assert_eq!(
        statuses(&unmatched),
        vec![("file_queue", RunStatus::Failed)]
    );
    assert_eq!(unmatched.status, RunStatus::Failed);

    let stopped = run_steps(
        "stopped",
        vec![
            exiting("file_queue", 3, vec![on_exit(3, ConditionAction::Stop)]),
            exiting("after", 0, vec![]),
        ],
    )
    .await;
    assert_eq!(statuses(&stopped), vec![("file_queue", RunStatus::Failed)]);
    assert_eq!(stopped.status, RunStatus::Failed);
}

#[cfg(unix)] // the step runs `sh -c "exit N"`, and Windows has no sh
#[tokio::test]
async fn a_goto_past_its_max_iterations_or_to_a_missing_step_stays_failed() {
    let capped = run_steps(
        "capped",
        vec![exiting(
            "retry",
            3,
            vec![on_exit(3, goto("retry", Some(1)))],
        )],
    )
    .await;
    assert_eq!(
        statuses(&capped),
        vec![("retry", RunStatus::Routed), ("retry", RunStatus::Failed)]
    );
    assert_eq!(capped.status, RunStatus::Failed);

    let missing = run_steps(
        "missing-target",
        vec![exiting(
            "file_queue",
            3,
            vec![on_exit(3, goto("gone", None))],
        )],
    )
    .await;
    assert_eq!(statuses(&missing), vec![("file_queue", RunStatus::Failed)]);
    assert_eq!(missing.status, RunStatus::Failed);
}
