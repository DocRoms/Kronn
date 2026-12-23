//! A hydrated prompt can change how much output an Exec step keeps.
use crate::db::Database;
use crate::models::{StepType, WorkflowStep};

#[path = "../workflows/quick_prompt_fixture.rs"]
mod fixture;
use fixture::{blank_step, make_qp, seed_qp};

/// KT-2594 — the prompt that reads the output may live in the Quick Prompt.
#[tokio::test]
async fn an_exec_output_read_by_a_quick_prompt_gets_the_agent_limit() {
    use crate::workflows::exec_step::{output_limit_in_run, MAX_AGENT_INPUT_BYTES};
    let db = Database::open_in_memory().unwrap();
    seed_qp(
        &db,
        make_qp("reads", "Review {{steps.write_ctx.data.stdout}}"),
    )
    .await;
    seed_qp(
        &db,
        make_qp("other", "Review {{steps.write_ctx.data.stdout_file}}"),
    )
    .await;
    let exec = WorkflowStep {
        name: "write_ctx".into(),
        step_type: StepType::Exec,
        ..WorkflowStep::default()
    };
    for (prompt, raised) in [("reads", true), ("other", false), ("missing", false)] {
        let steps = [exec.clone(), blank_step(Some(prompt.into()))];
        let limit = output_limit_in_run(&exec, &steps, &[], &db, None).await;
        assert_eq!(limit == MAX_AGENT_INPUT_BYTES, raised, "{prompt}");
    }
}
