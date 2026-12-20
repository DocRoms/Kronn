//! KT-2479 — a tool call Kronn refused shows in the step's stored result, and
//! the next step, a resumed run and a parent still read the agent's answer as
//! it wrote it. Only the notices Kronn recorded adding are left out.
use super::gate_guard_runs::on_big_stack;
use super::*;

const ANSWER: &str = r#"{"pr": 42, "ids": ["a", "b"]}"#;
const REFUSED: &str = "the call to `bash` — this agent runs below Full access.";
/// A real answer that reads like a refusal line.
const LOOKALIKE: &str = "Approval denied: demande 42\n\nmotif";
const APPROVAL_DENIED: &str = crate::workflows::steps::APPROVAL_DENIED_PREFIX;

type Prompts = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

/// Answers `answer` after the refused tool calls `denials`, and records the
/// prompt of the step that reads it (the one with `<<<…>>>`).
struct Turn {
    answer: &'static str,
    denials: Vec<String>,
    read_prompts: Prompts,
}

#[async_trait::async_trait]
impl crate::acp::AcpTransport for Turn {
    async fn initialize(
        &self,
        _: crate::acp::AcpInitialize,
    ) -> Result<crate::acp::AcpNegotiatedCapabilities, crate::acp::AcpError> {
        Ok(crate::acp::AcpNegotiatedCapabilities {
            protocol_version: 1,
            capabilities: std::collections::BTreeSet::from([
                crate::acp::AcpCapability::Sessions,
                crate::acp::AcpCapability::Streaming,
                crate::acp::AcpCapability::Cancellation,
                crate::acp::AcpCapability::McpInjection,
            ]),
        })
    }
    async fn create_session(&self) -> Result<crate::acp::AcpSessionTarget, crate::acp::AcpError> {
        crate::acp::AcpSessionTarget::new(crate::acp::AcpAgent::ClaudeCode, "refused-turn")
    }
    async fn config_options(&self) -> Vec<crate::acp::AcpConfigOption> {
        Vec::new()
    }
    async fn set_config_option(
        &self,
        _: &crate::acp::AcpSessionTarget,
        _: &str,
        _: &str,
    ) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
    async fn resume_session(
        &self,
        _: &crate::acp::AcpSessionTarget,
    ) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
    async fn prompt(
        &self,
        _: &crate::acp::AcpSessionTarget,
        prompt: &str,
        events: tokio::sync::mpsc::Sender<crate::acp::AcpSessionEvent>,
    ) -> Result<(), crate::acp::AcpError> {
        let answer = if prompt.contains("<<<") {
            self.read_prompts.lock().unwrap().push(prompt.to_string());
            "read"
        } else {
            self.answer
        };
        let _ = events
            .send(crate::acp::AcpSessionEvent::TextDelta(answer.into()))
            .await;
        let _ = events.send(crate::acp::AcpSessionEvent::Completed).await;
        Ok(())
    }
    async fn cancel(&self, _: &crate::acp::AcpSessionTarget) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
    async fn shutdown(&self) -> Result<(), crate::acp::AcpError> {
        Ok(())
    }
    fn permission_denials(&self) -> Vec<String> {
        self.denials.clone()
    }
}

fn refused(answer: &'static str, read_prompts: &Prompts) -> Turn {
    Turn {
        answer,
        denials: vec![REFUSED.into()],
        read_prompts: read_prompts.clone(),
    }
}

/// `produce` answers; `consume` reads it as `previous_step.output`.
async fn fixture(
    state: &crate::AppState,
    id: &str,
    turn: impl FnOnce(&Prompts) -> Turn,
) -> (
    tempfile::TempDir,
    crate::agents::runner::test_acp_routes::RouteGuard,
    Workflow,
    Prompts,
) {
    let repo = tempfile::TempDir::new().unwrap();
    insert_project_at(state, &format!("proj-{id}"), repo.path()).await;
    let repo_path = repo.path().to_string_lossy().into_owned();
    let work_dir =
        crate::agents::runner::resolve_agent_work_dir(Some(&repo_path), &repo_path).unwrap();
    let read_prompts = Prompts::default();
    let route = crate::agents::runner::test_acp_routes::route(
        &work_dir,
        std::sync::Arc::new(turn(&read_prompts)),
    );
    let mut workflow = make_workflow_with_artifacts(Default::default());
    workflow.id = format!("wf-{id}");
    workflow.project_id = Some(format!("proj-{id}"));
    let mut produce = fake_step("produce");
    produce.prompt_template = "Give the PR as JSON".into();
    let mut consume = fake_step("consume");
    consume.prompt_template = "<<<{{previous_step.output}}>>>".into();
    workflow.steps = vec![produce, consume];
    (repo, route, workflow, read_prompts)
}

/// What the reading step received between its markers.
fn read_value(prompts: &Prompts) -> String {
    let prompts = prompts.lock().unwrap();
    let prompt = prompts.last().expect("the reading step ran");
    let start = prompt.find("<<<").unwrap() + 3;
    let end = prompt.rfind(">>>").unwrap();
    prompt[start..end].to_string()
}

fn read_json(prompts: &Prompts) -> serde_json::Value {
    let value = read_value(prompts);
    serde_json::from_str(&value).unwrap_or_else(|e| panic!("{e}: {value}"))
}

fn answer_json() -> serde_json::Value {
    serde_json::from_str(ANSWER).unwrap()
}

/// A stored Agent result, with the notices Kronn recorded adding, if any.
fn agent_result(name: &str, output: String, notices: Option<String>) -> StepResult {
    let mut result = fake_result(name);
    result.output = output;
    result.agent_provenance = Some(Box::new(WorkflowAgentProvenance {
        output_notices: notices,
        ..Default::default()
    }));
    result
}

fn refusal_prefix() -> String {
    format!("{APPROVAL_DENIED} {REFUSED}\n\n")
}

async fn run_through(state: &crate::AppState, workflow: &Workflow, id: &str) -> WorkflowRun {
    let (_, tokens, agents) = test_state_and_configs();
    let mut run = pending_run(id, &workflow.id);
    run.project_id = workflow.project_id.clone();
    insert_wf_and_run(state, workflow, &run).await;
    execute_run(
        state.clone(),
        workflow,
        &mut run,
        &tokens,
        &agents,
        None,
        None,
        None,
    )
    .await
    .expect("run");
    assert_eq!(run.status, RunStatus::Success, "{:?}", run.step_results);
    stored_run(state, &run.id).await
}

#[tokio::test]
async fn the_next_step_reads_the_answer_without_the_refusal_lines() {
    let (state, _, _) = test_state_and_configs();
    let (_repo, _route, workflow, prompts) =
        fixture(&state, "refused-json", |p| refused(ANSWER, p)).await;
    let run = run_through(&state, &workflow, "run-refused-json").await;

    assert_eq!(
        run.step_results[0].output,
        format!("{}{ANSWER}", refusal_prefix()),
        "the run view keeps the refusal"
    );
    assert_eq!(read_json(&prompts), answer_json());
}

#[tokio::test]
async fn an_answer_that_reads_like_a_refusal_reaches_the_next_step_whole() {
    let (state, _, _) = test_state_and_configs();
    let (_repo, _route, workflow, prompts) = fixture(&state, "lookalike", |p| Turn {
        answer: LOOKALIKE,
        denials: Vec::new(),
        read_prompts: p.clone(),
    })
    .await;
    run_through(&state, &workflow, "run-lookalike").await;

    assert_eq!(read_value(&prompts), LOOKALIKE);
}

#[tokio::test]
async fn a_resumed_run_reads_the_stored_answer_without_the_refusal_lines() {
    let (state, tokens, agents) = test_state_and_configs();
    let (_repo, _route, mut workflow, prompts) =
        fixture(&state, "refused-resume", |p| refused(ANSWER, p)).await;
    workflow.steps[0].prompt_template = "Never asked again".into();
    let mut run = pending_run("run-refused-resume", &workflow.id);
    run.project_id = workflow.project_id.clone();
    run.status = RunStatus::Interrupted;
    run.step_results.push(agent_result(
        "produce",
        format!("{}{ANSWER}", refusal_prefix()),
        Some(refusal_prefix()),
    ));
    insert_wf_and_run(&state, &workflow, &run).await;

    let reloaded_workflow = stored_workflow(&state, &workflow.id).await;
    let mut reloaded_run = stored_run(&state, &run.id).await;
    claim_interrupted_run(&state, &mut reloaded_run, false)
        .await
        .expect("claim");
    resume_interrupted_run(
        state.clone(),
        &reloaded_workflow,
        &mut reloaded_run,
        &tokens,
        &agents,
        None,
    )
    .await
    .expect("resume");

    assert_eq!(
        reloaded_run.status,
        RunStatus::Success,
        "{:?}",
        reloaded_run.step_results
    );
    assert_eq!(read_json(&prompts), answer_json());
}

/// A step that ran no agent, an old result with no record, and a record the
/// stored output no longer starts with: the value is read whole.
#[test]
fn only_a_recorded_prefix_the_output_still_starts_with_is_left_out() {
    let previous = |results: &[StepResult]| {
        let mut ctx = TemplateContext::new();
        replay_prior_results(&mut ctx, results);
        ctx.render("{{previous_step.output}}").unwrap()
    };

    let mut ctx = TemplateContext::new();
    let mut notify = fake_step("notify");
    notify.step_type = StepType::Notify;
    let mut plain = fake_result("notify");
    plain.output = LOOKALIKE.into();
    record_step_completion(&notify, &mut plain, &mut ctx, None);
    assert_eq!(ctx.render("{{previous_step.output}}").unwrap(), LOOKALIKE);
    assert_eq!(previous(&[plain]), LOOKALIKE);

    let unrecorded = agent_result("old", LOOKALIKE.into(), None);
    assert_eq!(previous(&[unrecorded]), LOOKALIKE);

    let multibyte = "Réponse : été 🎉 — 42";
    let prefix = format!("{APPROVAL_DENIED} l’appel à `écrire` — refusé.\n\n");
    let recorded = agent_result(
        "fresh",
        format!("{prefix}{multibyte}"),
        Some(prefix.clone()),
    );
    assert_eq!(recorded.answer(), multibyte);
    assert_eq!(previous(&[recorded]), multibyte);

    // Cut inside the prefix (a capped output), or rewritten: nothing is removed.
    let cut_at = prefix.find('é').unwrap();
    let truncated = format!("{}[… cut …]{multibyte}", &prefix[..cut_at]);
    let rewritten = format!("{APPROVAL_DENIED} autre chose\n\n{multibyte}");
    for output in [truncated, rewritten] {
        let stale = agent_result("stale", output.clone(), Some(prefix.clone()));
        assert_eq!(previous(&[stale]), output);
    }
}

/// A parent whose sub-workflow's last step was refused a tool reads the
/// child's answer in `data.last_output`, in single and in foreach mode.
async fn parent_reads_last_output(id: &str, foreach: bool) {
    let (state, _, _) = test_state_and_configs();
    let repo = git_project(&state, &format!("proj-{id}")).await;
    std::fs::write(repo.path().join("tasks.json"), r#"[{"id":"T1"}]"#).unwrap();
    git_in(repo.path(), &["add", "tasks.json"]).await;
    git_in(repo.path(), &["commit", "-q", "-m", "items"]).await;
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

    let mut child = make_workflow_with_artifacts(Default::default());
    child.id = format!("child-{id}");
    child.name = "produce one".into();
    let mut produce = fake_step("produce");
    produce.prompt_template = "Give the PR as JSON".into();
    child.steps = vec![produce];
    let child_db = child.clone();
    state
        .db
        .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &child_db))
        .await
        .unwrap();

    let mut workflow = make_workflow_with_artifacts(Default::default());
    workflow.id = format!("wf-{id}");
    workflow.project_id = Some(format!("proj-{id}"));
    let mut sub = fake_step("sub");
    sub.step_type = StepType::SubWorkflow;
    sub.sub_workflow_id = Some(child.id.clone());
    if foreach {
        sub.sub_workflow_foreach_file = Some("tasks.json".into());
    }
    let mut consume = fake_step("consume");
    consume.prompt_template = "<<<{{steps.sub.data.last_output}}>>>".into();
    workflow.steps = vec![sub, consume];

    let prompts = Prompts::default();
    let work_dir = crate::agents::runner::resolve_agent_work_dir(
        Some(&worktree.to_string_lossy()),
        &worktree.to_string_lossy(),
    )
    .unwrap();
    let _route = crate::agents::runner::test_acp_routes::route(
        &work_dir,
        std::sync::Arc::new(refused(ANSWER, &prompts)),
    );
    let mut run = pending_run(&format!("run-{id}"), &workflow.id);
    run.workspace_path = Some(worktree.to_string_lossy().into_owned());
    insert_wf_and_run(&state, &workflow, &run).await;
    let (_, tokens, agents) = test_state_and_configs();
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

    assert_eq!(run.status, RunStatus::Success, "{:?}", run.step_results);
    assert_eq!(read_json(&prompts), answer_json());
}

#[test]
fn a_parent_reads_the_child_answer_without_the_refusal_lines() {
    on_big_stack(parent_reads_last_output("refused-single", false));
}

#[test]
fn a_foreach_parent_reads_the_child_answer_without_the_refusal_lines() {
    on_big_stack(parent_reads_last_output("refused-foreach", true));
}
