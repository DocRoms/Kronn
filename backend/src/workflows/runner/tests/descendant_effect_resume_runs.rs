//! KT-2088 — resuming a parent run, Interrupted or Failed, from a SubWorkflow
//! step replays its sub-workflows: when one they reach (any depth) has a step
//! with an external effect, only a human's confirmation replays it. Each
//! effect appends a line to a local file; the tests count those lines.

use super::gate_guard_runs::on_big_stack;
use super::*;
use crate::api::workflows::WorkflowWriter;

#[derive(Clone, Copy)]
enum Leaf {
    /// The effect runs, then a later step fails until `ready` exists.
    FailsAfter,
    /// The effect runs, then holds until `release` exists: the backend dies
    /// while it is in flight (intent recorded, no result).
    HeldDuring,
    /// The effect completes, then a later step holds until `release` exists.
    HeldAfter,
}

struct Tree {
    state: crate::AppState,
    run_id: String,
    control: tempfile::TempDir,
    _repo: Option<tempfile::TempDir>,
}

impl Tree {
    fn path(&self, name: &str) -> std::path::PathBuf {
        self.control.path().join(name)
    }

    fn effects(&self) -> usize {
        std::fs::read_to_string(self.path("effects"))
            .map(|text| text.lines().count())
            .unwrap_or(0)
    }
}

fn arg(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

fn sh_step(name: &str, script: &str, args: &[String]) -> WorkflowStep {
    let mut all = vec!["-c".to_string(), script.to_string()];
    all.extend(args.iter().cloned());
    let refs: Vec<&str> = all.iter().map(String::as_str).collect();
    exec_step(name, "sh", &refs)
}

fn leaf_steps(leaf: Leaf, control: &std::path::Path) -> Vec<WorkflowStep> {
    let effects = arg(&control.join("effects"));
    let started = arg(&control.join("started"));
    let release = arg(&control.join("release"));
    let ready = arg(&control.join("ready"));
    let effect = sh_step("effect", "echo x >> \"$0\"", std::slice::from_ref(&effects));
    match leaf {
        Leaf::FailsAfter => vec![effect, exec_step("check", "cat", &[ready.as_str()])],
        Leaf::HeldDuring => vec![sh_step(
            "effect",
            "echo x >> \"$0\"; touch \"$1\"; while [ ! -f \"$2\" ]; do sleep 0.05; done",
            &[effects, started, release],
        )],
        Leaf::HeldAfter => vec![
            effect,
            sh_step(
                "hold",
                "touch \"$0\"; while [ ! -f \"$1\" ]; do sleep 0.05; done",
                &[started, release],
            ),
        ],
    }
}

async fn insert_workflow(state: &crate::AppState, id: &str, steps: Vec<WorkflowStep>) -> Workflow {
    let mut workflow = make_workflow_with_artifacts(Default::default());
    workflow.id = id.into();
    workflow.name = id.into();
    workflow.exec_allowlist = vec!["sh".into(), "cat".into()];
    workflow.steps = steps;
    let stored = workflow.clone();
    state
        .db
        .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &stored))
        .await
        .unwrap();
    workflow
}

fn call(name: &str, target: &str, foreach: bool) -> WorkflowStep {
    let mut call = fake_step(name);
    call.step_type = StepType::SubWorkflow;
    call.sub_workflow_id = Some(target.into());
    if foreach {
        call.sub_workflow_foreach_file = Some("tasks.json".into());
    }
    call
}

/// A git project whose `tasks.json` holds one item, T1.
async fn project_with_one_item(state: &crate::AppState, project: &str) -> tempfile::TempDir {
    let repo = git_project(state, project).await;
    std::fs::write(repo.path().join("tasks.json"), r#"[{"id":"T1"}]"#).unwrap();
    git_in(repo.path(), &["add", "tasks.json"]).await;
    git_in(repo.path(), &["commit", "-q", "-m", "items"]).await;
    repo
}

/// A root isolated in its worktree whose only step calls the leaf (through a
/// middle sub-workflow when `depth`), once per item of `tasks.json` when
/// `foreach`.
async fn tree(key: &str, foreach: bool, depth: bool, leaf: Leaf) -> (Tree, Workflow, WorkflowRun) {
    let (state, _, _) = test_state_and_configs();
    let control = tempfile::TempDir::new().unwrap();
    let leaf_wf = insert_workflow(
        &state,
        &format!("wf-{key}-leaf"),
        leaf_steps(leaf, control.path()),
    )
    .await;
    let mut target = leaf_wf.id;
    if depth {
        let mid = insert_workflow(
            &state,
            &format!("wf-{key}-mid"),
            vec![call("call_leaf", &target, false)],
        )
        .await;
        target = mid.id;
    }
    let project = format!("proj-{key}");
    let repo = project_with_one_item(&state, &project).await;
    let mut workflow = make_workflow_with_artifacts(Default::default());
    workflow.id = format!("wf-{key}");
    workflow.name = key.into();
    workflow.project_id = Some(project.clone());
    workflow.workspace_config = Some(WorkspaceConfig {
        hooks: WorkspaceHooks::default(),
        require_isolation: true,
        main_tree_read_only: false,
        base_ref: None,
    });
    workflow.exec_allowlist = vec!["sh".into(), "cat".into()];
    workflow.steps = vec![call("call", &target, foreach)];
    let mut run = pending_run(&format!("run-{key}"), &workflow.id);
    run.project_id = Some(project);
    insert_wf_and_run(&state, &workflow, &run).await;
    let tree = Tree {
        state,
        run_id: run.id.clone(),
        control,
        _repo: Some(repo),
    };
    (tree, workflow, run)
}

async fn all_runs(state: &crate::AppState) -> Vec<WorkflowRun> {
    state
        .db
        .with_conn(|conn| {
            let mut stmt = conn.prepare("SELECT id FROM workflow_runs ORDER BY started_at")?;
            let ids = stmt
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let mut runs = Vec::new();
            for id in ids {
                runs.extend(crate::db::workflows::get_run(conn, &id)?);
            }
            Ok(runs)
        })
        .await
        .unwrap()
}

fn describe(runs: &[WorkflowRun]) -> Vec<String> {
    runs.iter()
        .map(|run| {
            format!(
                "{} {:?} parent={:?} intent={} steps={:?}",
                run.id,
                run.status,
                run.parent_run_id,
                run.state.contains_key(UNCERTAIN_SIDE_EFFECT_STATE_KEY),
                run.step_results
                    .iter()
                    .map(|result| format!("{}:{:?}", result.step_name, result.status))
                    .collect::<Vec<_>>()
            )
        })
        .collect()
}

/// The root ran to its end and failed: its leaf had its effect once.
async fn failed_tree(key: &str, foreach: bool, depth: bool) -> Tree {
    let (_, tokens, agents) = test_state_and_configs();
    let (tree, workflow, mut run) = tree(key, foreach, depth, Leaf::FailsAfter).await;
    execute_run(
        tree.state.clone(),
        &workflow,
        &mut run,
        &tokens,
        &agents,
        None,
        None,
        None,
    )
    .await
    .expect("a failed step is a run outcome");
    let runs = describe(&all_runs(&tree.state).await);
    assert_eq!(run.status, RunStatus::Failed, "{runs:#?}");
    assert_eq!(tree.effects(), 1, "{runs:#?}");
    let stored = kt2088_stored(&tree.state, &run.id).await;
    assert!(
        crate::workflows::failed_resume::is_resumable(&stored),
        "{runs:#?}"
    );
    std::fs::write(tree.path("ready"), "ready").unwrap();
    tree
}

/// The backend dies while the leaf holds (`started` written), then boots: every
/// run of the tree is reconciled Interrupted.
async fn crashed_tree(key: &str, foreach: bool, depth: bool, leaf: Leaf) -> Tree {
    let (_, tokens, agents) = test_state_and_configs();
    let (mut tree, workflow, mut run) = tree(key, foreach, depth, leaf).await;
    let task = {
        let state = tree.state.clone();
        tokio::spawn(async move {
            let _ = execute_run(
                state, &workflow, &mut run, &tokens, &agents, None, None, None,
            )
            .await;
        })
    };
    let started = tree.path("started");
    let reached = tokio::time::timeout(std::time::Duration::from_secs(120), async {
        while !started.exists() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await;
    if reached.is_err() {
        panic!(
            "the leaf never started: {:#?}",
            describe(&all_runs(&tree.state).await)
        );
    }
    task.abort();
    let _ = task.await;
    tree.state
        .db
        .with_conn(|conn| crate::db::workflows::reconcile_stale_runs(conn, -60).map(|_| ()))
        .await
        .unwrap();
    // The orphaned command exits; it appends nothing more.
    std::fs::write(tree.path("release"), "go").unwrap();
    tree.state = restarted(&tree.state);
    let runs = all_runs(&tree.state).await;
    let described = describe(&runs);
    assert!(
        runs.iter().all(|run| run.status == RunStatus::Interrupted),
        "{described:#?}"
    );
    if matches!(leaf, Leaf::HeldDuring) {
        assert!(
            runs.iter().any(|run| {
                run.state.contains_key(UNCERTAIN_SIDE_EFFECT_STATE_KEY)
                    && run.step_results.last().is_some_and(|result| {
                        result.step_name == "effect" && result.status == RunStatus::Running
                    })
            }),
            "the leaf recorded its intent and has no result: {described:#?}"
        );
    }
    assert_eq!(tree.effects(), 1, "{described:#?}");
    tree
}

async fn settled(state: &crate::AppState, run_id: &str) -> WorkflowRun {
    for _ in 0..600 {
        let run = kt2088_stored(state, run_id).await;
        if !matches!(run.status, RunStatus::Pending | RunStatus::Running) {
            return run;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("run {run_id} never settled");
}

/// What a resume request answered, and what followed.
struct Outcome {
    label: &'static str,
    accepted: bool,
    code: Option<String>,
    params: std::collections::BTreeMap<String, String>,
    status: RunStatus,
    effects: usize,
    detail: String,
}

impl std::fmt::Debug for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: accepted={} code={:?} params={:?} root={:?} effects={} {}",
            self.label,
            self.accepted,
            self.code,
            self.params,
            self.status,
            self.effects,
            self.detail
        )
    }
}

/// Sends `body` as `caller`; an accepted resume is followed to its end.
async fn resume_with(
    tree: &Tree,
    label: &'static str,
    caller: WorkflowWriter,
    body: serde_json::Value,
) -> Outcome {
    let answer = kt2088_resume_as(&tree.state, &tree.run_id, caller, body).await;
    let status = if answer.success {
        settled(&tree.state, &tree.run_id).await.status
    } else {
        kt2088_stored(&tree.state, &tree.run_id).await.status
    };
    Outcome {
        label,
        accepted: answer.success,
        code: answer.error_code,
        params: answer.error_params,
        status,
        effects: tree.effects(),
        detail: format!(
            "error={:?} runs={:#?}",
            answer.error,
            describe(&all_runs(&tree.state).await)
        ),
    }
}

/// A human's resume from the run's view: it names the failure it read.
async fn human(tree: &Tree, confirm: bool) -> Outcome {
    let stored = kt2088_stored(&tree.state, &tree.run_id).await;
    let mut body = serde_json::json!({ "retry_uncertain_effect": confirm });
    if let Some(failure) = crate::workflows::failed_resume::failure(&stored) {
        body["failure_occurrence"] = serde_json::json!(failure.occurrence);
    }
    let label = if confirm {
        "human confirming"
    } else {
        "human without confirmation"
    };
    resume_with(tree, label, WorkflowWriter::Human, body).await
}

async fn agent(tree: &Tree, confirm: bool) -> Outcome {
    let (label, body) = if confirm {
        (
            "agent confirming",
            serde_json::json!({ "retry_uncertain_effect": true }),
        )
    } else {
        ("agent", serde_json::json!({}))
    };
    resume_with(tree, label, WorkflowWriter::Agent, body).await
}

/// The decision: without a human's confirmation the resume is refused, typed
/// and naming the SubWorkflow step, and the effect stays at one; an agent's
/// confirmation is refused; a human's runs the tree again, effect included.
async fn assert_needs_a_human(tree: &Tree, stopped: RunStatus) {
    let refused = vec![human(tree, false).await, agent(tree, false).await];
    assert!(
        refused.iter().all(|outcome| !outcome.accepted
            && outcome.code.as_deref() == Some("run_resume_uncertain_effect")
            && outcome.params.get("step").map(String::as_str) == Some("call")
            && outcome.params.get("step_type").map(String::as_str) == Some("SubWorkflow")
            && outcome.status == stopped
            && outcome.effects == 1),
        "{refused:#?}"
    );
    let agent_consent = agent(tree, true).await;
    assert!(
        !agent_consent.accepted
            && agent_consent.code.as_deref() == Some("run_resume_human_confirmation_required")
            && agent_consent.effects == 1,
        "{agent_consent:?}"
    );
    let confirmed = human(tree, true).await;
    assert!(
        confirmed.accepted && confirmed.status == RunStatus::Success && confirmed.effects == 2,
        "{confirmed:?}"
    );
}

async fn crashed_case(case: &str, foreach: bool, depth: bool, leaf: Leaf) {
    let tree = crashed_tree(&format!("kt2088-desc-{case}"), foreach, depth, leaf).await;
    assert_needs_a_human(&tree, RunStatus::Interrupted).await;
}

async fn failed_case(case: &str, foreach: bool, depth: bool) {
    let tree = failed_tree(&format!("kt2088-desc-{case}"), foreach, depth).await;
    assert_needs_a_human(&tree, RunStatus::Failed).await;
}

/// A. Interrupted root, foreach child interrupted in its effect step.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_a_foreach_child_interrupted_in_its_effect_needs_a_human() {
    on_big_stack(crashed_case("a", true, false, Leaf::HeldDuring));
}

/// B. Interrupted root, simple child interrupted in its effect step.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_b_simple_child_interrupted_in_its_effect_needs_a_human() {
    on_big_stack(crashed_case("b", false, false, Leaf::HeldDuring));
}

/// B2. Interrupted root, simple child interrupted on a later step, its effect
/// durably done: a fresh child would run it again.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_b2_simple_child_interrupted_after_its_effect_needs_a_human() {
    on_big_stack(crashed_case("b2", false, false, Leaf::HeldAfter));
}

/// C. Failed root on its SubWorkflow step; the child had its effect, then failed.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_c_failed_simple_child_effect_needs_a_human() {
    on_big_stack(failed_case("c", false, false));
}

/// D. Same as C through a foreach.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_d_failed_foreach_child_effect_needs_a_human() {
    on_big_stack(failed_case("d", true, false));
}

/// E1. Failed root; the effect belongs to the grandchild, not the direct child.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_e1_failed_grandchild_effect_needs_a_human() {
    on_big_stack(failed_case("e1", false, true));
}

/// E2. Interrupted root; foreach child → grandchild interrupted in its effect.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_e2_grandchild_interrupted_under_a_foreach_needs_a_human() {
    on_big_stack(crashed_case("e2", true, true, Leaf::HeldDuring));
}

/// A human's confirmation is bound to the failure it read: once the root
/// failed again, it is refused as stale and replays nothing.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_a_confirmation_of_an_earlier_failure_is_stale() {
    on_big_stack(async {
        let tree = failed_tree("kt2088-desc-stale", false, false).await;
        std::fs::remove_file(tree.path("ready")).unwrap();
        let read = crate::workflows::failed_resume::failure(
            &kt2088_stored(&tree.state, &tree.run_id).await,
        )
        .expect("a resumable failure")
        .occurrence;
        let replayed = human(&tree, true).await;
        assert!(
            replayed.accepted && replayed.status == RunStatus::Failed && replayed.effects == 2,
            "the human chose this replay, which failed again: {replayed:?}"
        );
        let body =
            serde_json::json!({ "retry_uncertain_effect": true, "failure_occurrence": read });
        let stale = resume_with(
            &tree,
            "human confirming the earlier failure",
            WorkflowWriter::Human,
            body,
        )
        .await;
        assert!(
            !stale.accepted
                && stale.code.as_deref() == Some("run_resume_stale")
                && stale.status == RunStatus::Failed
                && stale.effects == 2,
            "{stale:?}"
        );
    });
}

/// Removes the intent the root recorded, as a run interrupted before it was
/// recorded holds none; `unpinned` also drops its pinned definitions.
async fn as_legacy(tree: &Tree, unpinned: bool) {
    let mut stored = kt2088_stored(&tree.state, &tree.run_id).await;
    assert!(
        stored
            .state
            .remove(UNCERTAIN_SIDE_EFFECT_STATE_KEY)
            .is_some(),
        "the root recorded its SubWorkflow step's intent: {:?}",
        stored.state
    );
    let id = tree.run_id.clone();
    tree.state
        .db
        .with_conn(move |conn| {
            assert!(crate::db::workflows::store_interrupted_run_state(
                conn,
                &id,
                &stored.state
            )?);
            if unpinned {
                crate::db::workflow_run_pins::purge(conn, &id)?;
            }
            Ok(())
        })
        .await
        .unwrap();
}

/// A root interrupted in a SubWorkflow step before that step recorded its
/// intent meets the same decision, with or without its pinned definitions
/// (then fail-closed); the refusal leaves the intent its view asks about.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_a_root_interrupted_without_the_intent_needs_a_human() {
    on_big_stack(async {
        for (key, unpinned) in [("legacy", false), ("legacy-unpinned", true)] {
            let tree = crashed_tree(
                &format!("kt2088-desc-{key}"),
                false,
                false,
                Leaf::HeldDuring,
            )
            .await;
            as_legacy(&tree, unpinned).await;
            let refused = human(&tree, false).await;
            assert!(
                !refused.accepted
                    && refused.code.as_deref() == Some("run_resume_uncertain_effect")
                    && refused.effects == 1,
                "{key}: {refused:?}"
            );
            let kept = kt2088_stored(&tree.state, &tree.run_id).await;
            assert!(
                kept.state.contains_key(UNCERTAIN_SIDE_EFFECT_STATE_KEY),
                "{key}: the run's view asks the human: {:?}",
                kept.state
            );
            assert_needs_a_human(&tree, RunStatus::Interrupted).await;
        }
    });
}

/// The walk: it ends on a cycle, reads `on_failure`, and counts a workflow it
/// cannot load as an effect.
#[tokio::test]
#[serial_test::parallel]
async fn kt2088_descendant_the_reachability_walk_fails_closed() {
    let (state, _, _) = test_state_and_configs();
    insert_workflow(&state, "wf-walk-a", vec![call("to_b", "wf-walk-b", false)]).await;
    insert_workflow(
        &state,
        "wf-walk-b",
        vec![
            call("to_a", "wf-walk-a", false),
            json_data_step("only", serde_json::json!({ "n": 1 })),
        ],
    )
    .await;
    let mut compensated = make_workflow_with_artifacts(Default::default());
    compensated.id = "wf-walk-compensated".into();
    compensated.steps = vec![json_data_step("only", serde_json::json!({ "n": 1 }))];
    compensated.on_failure = vec![exec_step("undo", "true", &[])];
    state
        .db
        .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &compensated))
        .await
        .unwrap();
    let mut root = make_workflow_with_artifacts(Default::default());
    root.id = "wf-walk-root".into();
    root.steps = vec![
        call("to_a", "wf-walk-a", false),
        call("to_compensated", "wf-walk-compensated", false),
    ];
    let run = pending_run("run-walk-root", &root.id);
    insert_wf_and_run(&state, &root, &run).await;
    let (pinned, snapshot) = (root.clone(), run.clone());
    state
        .db
        .with_conn(move |conn| {
            crate::workflows::run_pins::pin_or_load(conn, &pinned, &snapshot)?
                .map_err(anyhow::Error::msg)?;
            Ok(())
        })
        .await
        .unwrap();
    let reach = |run_id: &'static str, target: &'static str| {
        let state = state.clone();
        async move {
            state
                .db
                .with_conn(move |conn| {
                    crate::workflows::sub_workflow_step::reachable_effect(
                        conn,
                        run_id,
                        &call("call", target, false),
                    )
                })
                .await
                .unwrap()
        }
    };
    assert_eq!(
        reach("run-walk-root", "wf-walk-a").await,
        None,
        "a cycle ends"
    );
    assert!(reach("run-walk-root", "wf-walk-compensated")
        .await
        .is_some());
    assert!(
        reach("run-walk-root", "wf-walk-missing").await.is_some(),
        "a workflow the run's pins do not hold"
    );
    assert!(
        reach("run-unpinned", "wf-walk-a").await.is_some(),
        "a run with no pinned definitions"
    );
}

// ─── F. Controls: no descendant effect to replay, the resume runs ───────────

async fn set_enabled(state: &crate::AppState, id: &str, enabled: bool) {
    let id = id.to_string();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE workflows SET enabled = ?2 WHERE id = ?1",
                rusqlite::params![id, enabled],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

/// A Failed root whose child ran only a JsonData step, then failed calling a
/// grandchild a human disabled after the root pinned it; re-enabled since.
async fn failed_without_effect(key: &str) -> Tree {
    let (state, tokens, agents) = test_state_and_configs();
    let leaf = insert_workflow(
        &state,
        &format!("wf-{key}-leaf"),
        vec![json_data_step("only", serde_json::json!({ "n": 1 }))],
    )
    .await;
    let mid = insert_workflow(
        &state,
        &format!("wf-{key}-mid"),
        vec![
            json_data_step("noop", serde_json::json!({ "n": 0 })),
            call("call_leaf", &leaf.id, false),
        ],
    )
    .await;
    let mut workflow = make_workflow_with_artifacts(Default::default());
    workflow.id = format!("wf-{key}");
    workflow.name = key.into();
    workflow.steps = vec![call("call", &mid.id, false)];
    let mut run = pending_run(&format!("run-{key}"), &workflow.id);
    insert_wf_and_run(&state, &workflow, &run).await;
    let (pinned, snapshot) = (workflow.clone(), run.clone());
    state
        .db
        .with_conn(move |conn| {
            crate::workflows::run_pins::pin_or_load(conn, &pinned, &snapshot)?
                .map_err(anyhow::Error::msg)?;
            Ok(())
        })
        .await
        .unwrap();
    set_enabled(&state, &leaf.id, false).await;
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
    .expect("a failed step is a run outcome");
    let runs = describe(&all_runs(&state).await);
    assert_eq!(run.status, RunStatus::Failed, "{runs:#?}");
    assert!(
        crate::workflows::failed_resume::is_resumable(&kt2088_stored(&state, &run.id).await),
        "{runs:#?}"
    );
    set_enabled(&state, &leaf.id, true).await;
    Tree {
        state,
        run_id: run.id,
        control: tempfile::TempDir::new().unwrap(),
        _repo: None,
    }
}

/// F1. A Failed root whose descendants ran no effect resumes without any
/// confirmation, for a human and for an agent, and runs to its end.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_f1_failed_root_whose_child_ran_no_effect_resumes() {
    on_big_stack(async {
        let mut outcomes = Vec::new();
        for (tag, as_human) in [("h", true), ("a", false)] {
            let tree = failed_without_effect(&format!("kt2088-desc-f1-{tag}")).await;
            outcomes.push(if as_human {
                human(&tree, false).await
            } else {
                agent(&tree, false).await
            });
        }
        assert!(
            outcomes
                .iter()
                .all(|outcome| outcome.accepted && outcome.status == RunStatus::Success),
            "{outcomes:#?}"
        );
    });
}

fn placeholder(name: &str) -> StepResult {
    let mut result = fake_result(name);
    result.status = RunStatus::Running;
    result
}

/// An Interrupted root whose child was interrupted on a JsonData step after
/// another JsonData step, as boot reconciliation leaves them.
async fn interrupted_without_effect(key: &str, foreach: bool) -> Tree {
    let (state, _, _) = test_state_and_configs();
    let child = insert_workflow(
        &state,
        &format!("wf-{key}-child"),
        vec![
            json_data_step("noop", serde_json::json!({ "n": 0 })),
            json_data_step("only", serde_json::json!({ "n": 1 })),
        ],
    )
    .await;
    let mut workflow = make_workflow_with_artifacts(Default::default());
    workflow.id = format!("wf-{key}");
    workflow.name = key.into();
    workflow.steps = vec![call("call", &child.id, foreach)];
    let mut run = pending_run(&format!("run-{key}"), &workflow.id);
    let repo = if foreach {
        let project = format!("proj-{key}");
        let repo = project_with_one_item(&state, &project).await;
        let worktree = repo.path().join("run-worktree");
        git_in(
            repo.path(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "run-branch",
                worktree.to_str().unwrap(),
            ],
        )
        .await;
        workflow.project_id = Some(project.clone());
        run.project_id = Some(project);
        run.workspace_path = Some(worktree.to_string_lossy().into_owned());
        Some(repo)
    } else {
        None
    };
    run.status = RunStatus::Interrupted;
    run.finished_at = Some(chrono::Utc::now());
    run.step_results = vec![placeholder("call")];
    insert_wf_and_run(&state, &workflow, &run).await;
    let (pinned, snapshot) = (workflow.clone(), run.clone());
    state
        .db
        .with_conn(move |conn| {
            crate::workflows::run_pins::pin_or_load(conn, &pinned, &snapshot)?
                .map_err(anyhow::Error::msg)?;
            Ok(())
        })
        .await
        .unwrap();
    let mut child_run = pending_run(&format!("run-{key}-child"), &child.id);
    child_run.run_type = "subworkflow".into();
    child_run.parent_run_id = Some(run.id.clone());
    child_run.project_id = run.project_id.clone();
    child_run.status = RunStatus::Interrupted;
    child_run.finished_at = Some(chrono::Utc::now());
    child_run.trigger_context = Some(if foreach {
        serde_json::json!({ "__subwf_depth__": 1, "__subwf_item__": 0, "__subwf_item_id__": "T1" })
    } else {
        serde_json::json!({ "__subwf_depth__": 1 })
    });
    child_run.step_results = vec![fake_result("noop"), placeholder("only")];
    state
        .db
        .with_conn(move |conn| crate::db::workflows::insert_run(conn, &child_run))
        .await
        .unwrap();
    Tree {
        state,
        run_id: run.id,
        control: tempfile::TempDir::new().unwrap(),
        _repo: repo,
    }
}

/// F2. An Interrupted root whose child was interrupted on a step without
/// effect resumes without any confirmation, simple and foreach, for a human
/// and for an agent, and runs to its end.
#[test]
#[serial_test::parallel]
fn kt2088_descendant_f2_interrupted_root_whose_child_ran_no_effect_resumes() {
    on_big_stack(async {
        let mut outcomes = Vec::new();
        for (shape, foreach) in [("s", false), ("f", true)] {
            for (tag, as_human) in [("h", true), ("a", false)] {
                let tree =
                    interrupted_without_effect(&format!("kt2088-desc-f2{shape}-{tag}"), foreach)
                        .await;
                outcomes.push(if as_human {
                    human(&tree, false).await
                } else {
                    agent(&tree, false).await
                });
            }
        }
        assert!(
            outcomes
                .iter()
                .all(|outcome| outcome.accepted && outcome.status == RunStatus::Success),
            "{outcomes:#?}"
        );
    });
}

/// A root interrupted by an earlier version in an Agent step its author marked
/// `external_effect` holds no intent: its resume asks the human all the same.
#[tokio::test]
#[serial_test::parallel]
async fn kt2088_descendant_a_root_interrupted_in_a_marked_step_without_the_intent_needs_a_human() {
    let (state, _, _) = test_state_and_configs();
    let mut workflow = make_workflow_with_artifacts(Default::default());
    workflow.id = "wf-kt2088-legacy-marked".into();
    let mut publish = fake_step("publish");
    publish.external_effect = true;
    workflow.steps = vec![
        json_data_step("first", serde_json::json!({ "n": 1 })),
        publish,
    ];
    let mut run = pending_run("run-kt2088-legacy-marked", &workflow.id);
    run.status = RunStatus::Interrupted;
    run.finished_at = Some(chrono::Utc::now());
    run.step_results = vec![fake_result("first"), placeholder("publish")];
    insert_wf_and_run(&state, &workflow, &run).await;
    let (pinned, snapshot) = (workflow.clone(), run.clone());
    state
        .db
        .with_conn(move |conn| {
            crate::workflows::run_pins::pin_or_load(conn, &pinned, &snapshot)?
                .map_err(anyhow::Error::msg)?;
            Ok(())
        })
        .await
        .unwrap();
    let tree = Tree {
        state,
        run_id: run.id.clone(),
        control: tempfile::TempDir::new().unwrap(),
        _repo: None,
    };

    let refused = vec![human(&tree, false).await, agent(&tree, false).await];
    assert!(
        refused.iter().all(|outcome| !outcome.accepted
            && outcome.code.as_deref() == Some("run_resume_uncertain_effect")
            && outcome.params.get("step").map(String::as_str) == Some("publish")
            && outcome.params.get("step_type").map(String::as_str) == Some("Agent")
            && outcome.status == RunStatus::Interrupted),
        "{refused:#?}"
    );
    let agent_consent = agent(&tree, true).await;
    assert_eq!(
        agent_consent.code.as_deref(),
        Some("run_resume_human_confirmation_required"),
        "{agent_consent:?}"
    );
    let mut confirmed = kt2088_stored(&tree.state, &tree.run_id).await;
    assert!(
        confirmed
            .state
            .contains_key(UNCERTAIN_SIDE_EFFECT_STATE_KEY),
        "the run's view asks the human: {:?}",
        confirmed.state
    );
    claim_interrupted_run(&tree.state, &mut confirmed, true)
        .await
        .expect("claimed once a human confirms");
}

// ─── Security review: every directly resumable run fails closed ────────────

async fn pin(state: &crate::AppState, workflow: &Workflow, run: &WorkflowRun) {
    let (pinned, snapshot) = (workflow.clone(), run.clone());
    state
        .db
        .with_conn(move |conn| {
            crate::workflows::run_pins::pin_or_load(conn, &pinned, &snapshot)?
                .map_err(anyhow::Error::msg)?;
            Ok(())
        })
        .await
        .unwrap();
}

/// A step its author marked `external_effect` (a JsonData: no test runs an agent).
fn marked(name: &str) -> WorkflowStep {
    let mut step = json_data_step(name, serde_json::json!({ "n": 1 }));
    step.external_effect = true;
    step
}

fn data(name: &str) -> WorkflowStep {
    json_data_step(name, serde_json::json!({ "n": 1 }))
}

/// An Interrupted root of `steps` and `on_failure`, its `done` steps finished,
/// stopped in `in_flight` as an earlier version left it: no intent recorded;
/// pinned unless `unpinned`.
async fn interrupted_root(
    key: &str,
    steps: Vec<WorkflowStep>,
    on_failure: Vec<WorkflowStep>,
    done: &[&str],
    in_flight: &str,
    unpinned: bool,
) -> Tree {
    let (state, _, _) = test_state_and_configs();
    let mut workflow = make_workflow_with_artifacts(Default::default());
    workflow.id = format!("wf-{key}");
    workflow.steps = steps;
    workflow.on_failure = on_failure;
    let mut run = pending_run(&format!("run-{key}"), &workflow.id);
    run.status = RunStatus::Interrupted;
    run.finished_at = Some(chrono::Utc::now());
    run.step_results = done.iter().map(|name| fake_result(name)).collect();
    run.step_results.push(placeholder(in_flight));
    insert_wf_and_run(&state, &workflow, &run).await;
    if !unpinned {
        pin(&state, &workflow, &run).await;
    }
    Tree {
        state,
        run_id: run.id,
        control: tempfile::TempDir::new().unwrap(),
        _repo: None,
    }
}

fn refused_with(outcomes: &[Outcome], code: &str) -> bool {
    outcomes
        .iter()
        .all(|outcome| !outcome.accepted && outcome.code.as_deref() == Some(code))
}

/// 1. A child or a batch run is never resumed directly: its old in-flight
/// effect would replay with no human. Refused typed, nothing claimed.
#[tokio::test]
#[serial_test::parallel]
async fn kt2088_review_a_child_or_batch_run_is_not_resumed_directly() {
    let tree = interrupted_root(
        "kt2088-review-child-root",
        vec![call("call", "wf-kt2088-review-child", false)],
        vec![],
        &[],
        "call",
        false,
    )
    .await;
    let child_wf = insert_workflow(
        &tree.state,
        "wf-kt2088-review-child",
        vec![marked("publish")],
    )
    .await;
    let mut child = pending_run("run-kt2088-review-child", &child_wf.id);
    child.run_type = "subworkflow".into();
    child.parent_run_id = Some(tree.run_id.clone());
    child.status = RunStatus::Interrupted;
    child.step_results = vec![placeholder("publish")];
    let mut batch = pending_run("run-kt2088-review-batch", &child_wf.id);
    batch.run_type = "batch".into();
    batch.status = RunStatus::Interrupted;
    batch.step_results = vec![placeholder("publish")];
    let rows = vec![child.clone(), batch.clone()];
    tree.state
        .db
        .with_conn(move |conn| {
            for row in &rows {
                crate::db::workflows::insert_run(conn, row)?;
            }
            Ok(())
        })
        .await
        .unwrap();
    for (id, code) in [
        (&child.id, "run_resume_child"),
        (&batch.id, "run_resume_batch"),
    ] {
        let direct = Tree {
            state: tree.state.clone(),
            run_id: id.clone(),
            control: tempfile::TempDir::new().unwrap(),
            _repo: None,
        };
        let outcomes = vec![
            human(&direct, false).await,
            human(&direct, true).await,
            agent(&direct, false).await,
        ];
        assert!(refused_with(&outcomes, code), "{code}: {outcomes:#?}");
        assert!(
            outcomes
                .iter()
                .all(|outcome| outcome.status == RunStatus::Interrupted),
            "{outcomes:#?}"
        );
    }
}

/// 2. An old run stopped in an `on_failure` step with an effect is refused even
/// confirmed: a resume never runs a compensation step again, so a confirmation
/// would be for a replay that does not happen.
#[tokio::test]
#[serial_test::parallel]
async fn kt2088_review_an_old_run_stopped_in_an_on_failure_step_is_refused() {
    let tree = interrupted_root(
        "kt2088-review-on-failure",
        vec![data("first")],
        vec![marked("undo")],
        &["first"],
        "undo",
        false,
    )
    .await;
    let outcomes = vec![
        human(&tree, false).await,
        agent(&tree, false).await,
        human(&tree, true).await,
    ];
    assert!(
        refused_with(&outcomes, "run_resume_unknown_replay")
            && outcomes
                .iter()
                .all(|outcome| outcome.params.get("step").map(String::as_str) == Some("undo")),
        "{outcomes:#?}"
    );
}

/// 2. Two steps share the name of the step in flight and one may have an
/// effect: which one ran cannot be told, so the resume is refused even
/// confirmed, never read as the quiet one.
#[tokio::test]
#[serial_test::parallel]
async fn kt2088_review_a_name_two_steps_share_is_refused() {
    let tree = interrupted_root(
        "kt2088-review-shared-name",
        vec![data("first"), data("cleanup")],
        vec![marked("cleanup")],
        &["first"],
        "cleanup",
        false,
    )
    .await;
    let outcomes = vec![
        human(&tree, false).await,
        agent(&tree, false).await,
        human(&tree, true).await,
    ];
    assert!(
        refused_with(&outcomes, "run_resume_unknown_replay"),
        "{outcomes:#?}"
    );
}

/// 2. An old run with no pinned definition: the step it stopped in, as the
/// live definition names it, asks the human whatever its type; a step the live
/// definition no longer names cannot be told, and is refused even confirmed.
#[tokio::test]
#[serial_test::parallel]
async fn kt2088_review_an_unpinned_old_run_fails_closed() {
    let known = interrupted_root(
        "kt2088-review-unpinned-known",
        vec![data("first"), data("think")],
        vec![],
        &["first"],
        "think",
        true,
    )
    .await;
    let outcomes = vec![human(&known, false).await, agent(&known, false).await];
    assert!(
        refused_with(&outcomes, "run_resume_uncertain_effect")
            && outcomes
                .iter()
                .all(|outcome| outcome.params.get("step").map(String::as_str) == Some("think")),
        "{outcomes:#?}"
    );
    let mut confirmed = kt2088_stored(&known.state, &known.run_id).await;
    claim_interrupted_run(&known.state, &mut confirmed, true)
        .await
        .expect("claimed once a human confirms");

    for (key, unpinned) in [
        ("kt2088-review-unpinned-renamed", true),
        ("kt2088-review-pinned-unknown", false),
    ] {
        let unknown = interrupted_root(
            key,
            vec![data("first")],
            vec![],
            &["first"],
            "renamed",
            unpinned,
        )
        .await;
        let outcomes = vec![
            human(&unknown, false).await,
            human(&unknown, true).await,
            agent(&unknown, false).await,
        ];
        assert!(
            refused_with(&outcomes, "run_resume_unknown_replay")
                && outcomes
                    .iter()
                    .all(|outcome| outcome.status == RunStatus::Interrupted),
            "{key}: {outcomes:#?}"
        );
    }
}

/// 4. An intent record that cannot be read is refused, never read as none.
#[tokio::test]
#[serial_test::parallel]
async fn kt2088_review_an_unreadable_intent_is_refused() {
    let interrupted = interrupted_root(
        "kt2088-review-unreadable",
        vec![data("first"), data("second")],
        vec![],
        &["first"],
        "second",
        false,
    )
    .await;
    let mut failed_wf = make_workflow_with_artifacts(Default::default());
    failed_wf.id = "wf-kt2088-review-unreadable-failed".into();
    failed_wf.steps = vec![data("first"), data("second")];
    let mut failed = pending_run("run-kt2088-review-unreadable-failed", &failed_wf.id);
    failed.status = RunStatus::Failed;
    failed.finished_at = Some(chrono::Utc::now());
    failed.step_results.push(fake_result("first"));
    let mut second = fake_result("second");
    second.status = RunStatus::Failed;
    failed.step_results.push(second);
    assert!(crate::workflows::failed_resume::mark(
        &failed_wf,
        &mut failed,
        false,
        &Default::default()
    ));
    insert_wf_and_run(&interrupted.state, &failed_wf, &failed).await;
    pin(&interrupted.state, &failed_wf, &failed).await;
    for id in [interrupted.run_id.clone(), failed.id.clone()] {
        let mut stored = kt2088_stored(&interrupted.state, &id).await;
        stored
            .state
            .insert(UNCERTAIN_SIDE_EFFECT_STATE_KEY.into(), "{not-json".into());
        let snap = crate::db::workflows::RunProgressSnapshot::from_run(&stored);
        interrupted
            .state
            .db
            .with_conn(move |conn| crate::db::workflows::update_run_progress(conn, snap))
            .await
            .unwrap();
        let tree = Tree {
            state: interrupted.state.clone(),
            run_id: id.clone(),
            control: tempfile::TempDir::new().unwrap(),
            _repo: None,
        };
        let outcomes = vec![
            human(&tree, false).await,
            human(&tree, true).await,
            agent(&tree, false).await,
        ];
        assert!(
            refused_with(&outcomes, "run_resume_unknown_replay"),
            "{id}: {outcomes:#?}"
        );
    }
}

/// 3. A run with no pinned definitions reads live ones, which may change under
/// it: its SubWorkflow step counts as reaching an effect.
#[tokio::test]
#[serial_test::parallel]
async fn kt2088_review_an_unpinned_walk_fails_closed() {
    let (state, _, _) = test_state_and_configs();
    insert_workflow(&state, "wf-kt2088-review-quiet", vec![data("only")]).await;
    let reached = state
        .db
        .with_conn(|conn| {
            crate::workflows::sub_workflow_step::reachable_effect(
                conn,
                "run-kt2088-review-unpinned",
                &call("call", "wf-kt2088-review-quiet", false),
            )
        })
        .await
        .unwrap();
    assert!(reached.is_some(), "{reached:?}");
}

/// 6. A walk past its node limit stops and counts as an effect.
#[test]
#[serial_test::parallel]
fn kt2088_review_a_walk_past_its_limit_fails_closed() {
    on_big_stack(async {
        let (state, _, _) = test_state_and_configs();
        let mut hub_steps = Vec::new();
        for leaf in 0..300 {
            let id = format!("wf-kt2088-review-leaf-{leaf}");
            insert_workflow(&state, &id, vec![data("only")]).await;
            hub_steps.push(call(&format!("call_{leaf}"), &id, false));
        }
        insert_workflow(&state, "wf-kt2088-review-hub", hub_steps).await;
        let mut root = make_workflow_with_artifacts(Default::default());
        root.id = "wf-kt2088-review-wide".into();
        root.steps = vec![call("call", "wf-kt2088-review-hub", false)];
        let run = pending_run("run-kt2088-review-wide", &root.id);
        insert_wf_and_run(&state, &root, &run).await;
        pin(&state, &root, &run).await;
        let reached = state
            .db
            .with_conn(|conn| {
                crate::workflows::sub_workflow_step::reachable_effect(
                    conn,
                    "run-kt2088-review-wide",
                    &call("call", "wf-kt2088-review-hub", false),
                )
            })
            .await
            .unwrap();
        assert!(
            reached.as_deref().is_some_and(|why| why.contains("limit")),
            "{reached:?}"
        );
    });
}

/// 5. What a SubWorkflow step reaches never marks a step of another type.
#[test]
fn kt2088_review_a_reached_effect_marks_only_a_sub_workflow_step() {
    let mut run = pending_run("run-kt2088-review-type", "wf");
    assert!(!record_side_effect_intent(&mut run, &data("only"), 0, true).unwrap());
    assert!(!run.state.contains_key(UNCERTAIN_SIDE_EFFECT_STATE_KEY));
}
