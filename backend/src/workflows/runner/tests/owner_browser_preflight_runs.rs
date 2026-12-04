//! A step that drives the owner's browser is held to the Full trust level by
//! the run preflight: a run below Full is refused before its first step runs,
//! not at the browser step after the earlier ones have spent their turns.

use super::*;
use crate::models::{TrustLevel, TrustScope};

fn browser_step(name: &str) -> WorkflowStep {
    let mut step = fake_step(name);
    step.agent = AgentType::ClaudeCode;
    step.agent_settings = Some(crate::models::AgentSettings {
        owner_browser: Some(true),
        ..Default::default()
    });
    step
}

async fn run_two_steps(id: &str, level: Option<TrustLevel>) -> WorkflowRun {
    let (state, tokens, agents) = test_state_and_configs();
    if let Some(level) = level {
        state
            .db
            .with_conn(move |conn| {
                crate::db::trust::set_level(conn, TrustScope::Instance, None, level, "test")
            })
            .await
            .unwrap();
    }
    let mut wf = make_workflow_with_artifacts(Default::default());
    wf.id = format!("wf-{id}");
    wf.steps = vec![fake_step("before"), browser_step("browse")];
    let mut run = pending_run(&format!("run-{id}"), &wf.id);
    insert_wf_and_run(&state, &wf, &run).await;
    execute_run(
        state.clone(),
        &wf,
        &mut run,
        &tokens,
        &agents,
        None,
        None,
        None,
    )
    .await
    .unwrap();
    run
}

#[tokio::test]
async fn a_run_below_full_is_refused_before_its_first_step() {
    if crate::core::env::is_docker() {
        return; // refused for Docker instead, by design
    }
    let run = run_two_steps("browser-standard", None).await;
    assert_eq!(run.status, RunStatus::Failed, "{:?}", run.step_results);
    assert_eq!(run.step_results.len(), 1, "{:?}", run.step_results);
    let refusal = &run.step_results[0];
    assert_eq!(refusal.step_name, "__preflight__");
    assert!(
        refusal.output.contains("'browse'") && refusal.output.contains("Full trust level"),
        "{}",
        refusal.output
    );
    assert!(
        !run.step_results
            .iter()
            .any(|result| result.step_name == "before"),
        "the earlier step never ran"
    );
    let trusted = run_two_steps("browser-trusted", Some(TrustLevel::Trusted)).await;
    assert_eq!(trusted.step_results[0].step_name, "__preflight__");
}
