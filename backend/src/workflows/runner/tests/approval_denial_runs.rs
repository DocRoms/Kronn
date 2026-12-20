//! KT-2479 — a tool call Kronn refused shows in the step's stored result, and
//! the next step still reads the agent's answer as it wrote it, on a resume too.
use super::*;

const ANSWER: &str = r#"{"pr": 42, "ids": ["a", "b"]}"#;
const REFUSED: &str = "the call to `bash` — this agent runs below Full access.";

/// Answers the first step with JSON after a refused tool call, and records the
/// prompt of the step that reads it.
struct RefusedThenAnswers {
    read_prompts: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl crate::acp::AcpTransport for RefusedThenAnswers {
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
            ANSWER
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
        vec![REFUSED.into()]
    }
}

type Prompts = std::sync::Arc<std::sync::Mutex<Vec<String>>>;

/// `produce` answers JSON after a refusal; `consume` reads it as `previous_step.output`.
async fn fixture(
    state: &crate::AppState,
    id: &str,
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
        std::sync::Arc::new(RefusedThenAnswers {
            read_prompts: read_prompts.clone(),
        }),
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

/// What the reading step received between its markers, parsed as JSON.
fn read_json(prompts: &Prompts) -> serde_json::Value {
    let prompts = prompts.lock().unwrap();
    let prompt = prompts.last().expect("the reading step ran");
    let start = prompt.find("<<<").unwrap() + 3;
    let end = prompt.rfind(">>>").unwrap();
    let value = &prompt[start..end];
    assert!(!value.contains(APPROVAL_DENIED), "{value}");
    serde_json::from_str(value).unwrap_or_else(|e| panic!("{e}: {value}"))
}

const APPROVAL_DENIED: &str = crate::workflows::steps::APPROVAL_DENIED_PREFIX;

#[tokio::test]
async fn the_next_step_reads_the_answer_without_the_refusal_lines() {
    let (state, tokens, agents) = test_state_and_configs();
    let (_repo, _route, workflow, prompts) = fixture(&state, "refused-json").await;
    let mut run = pending_run("run-refused-json", &workflow.id);
    run.project_id = workflow.project_id.clone();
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

    assert_eq!(run.status, RunStatus::Success, "{:?}", run.step_results);
    let stored = &stored_run(&state, &run.id).await.step_results[0];
    assert!(
        stored
            .output
            .contains(&format!("{APPROVAL_DENIED} {REFUSED}")),
        "the run view keeps the refusal: {}",
        stored.output
    );
    assert_eq!(
        read_json(&prompts),
        serde_json::from_str::<serde_json::Value>(ANSWER).unwrap()
    );
}

#[tokio::test]
async fn a_resumed_run_reads_the_stored_answer_without_the_refusal_lines() {
    let (state, tokens, agents) = test_state_and_configs();
    let (_repo, _route, mut workflow, prompts) = fixture(&state, "refused-resume").await;
    workflow.steps[0].prompt_template = "Never asked again".into();
    let mut run = pending_run("run-refused-resume", &workflow.id);
    run.project_id = workflow.project_id.clone();
    run.status = RunStatus::Interrupted;
    let mut produced = fake_result("produce");
    produced.output = format!("{APPROVAL_DENIED} {REFUSED}\n\n{ANSWER}");
    run.step_results.push(produced);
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
    assert_eq!(
        read_json(&prompts),
        serde_json::from_str::<serde_json::Value>(ANSWER).unwrap()
    );
}
