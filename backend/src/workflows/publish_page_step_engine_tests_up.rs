//! Tests of `workflows::publish_page_step` that need a higher layer.
use super::*;
use crate::models::{
    PublishPageDataConfig, PublishPageDataWrite, StepType, TransformDataConfig, TransformDataField,
    TransformDataOperation, WorkflowStep,
};
#[path = "publish_page_step_engine_tests_fixture.rs"]
mod fixture;
use fixture::step;

#[test]
fn a_stored_clear_write_may_omit_its_source_and_only_clear_may() {
    let step_with = |operation: &str| -> WorkflowStep {
        serde_json::from_value(serde_json::json!({
            "name": "publish", "step_type": {"type": "PublishPageData"},
            "page_publish": {"page_id": "stats", "writes": [{"dataset": "traffic", "operation": operation}]}
        }))
        .expect("a write without value_from deserializes")
    };
    let clear = step_with("clear");
    assert!(clear.page_publish.as_ref().unwrap().writes[0]
        .value_from
        .is_empty());
    assert!(crate::api::workflows::validate_step_required_fields(&clear).is_ok());
    for operation in ["replace", "append", "upsert"] {
        assert!(
            crate::api::workflows::validate_step_required_fields(&step_with(operation)).is_err(),
            "{operation} without value_from is refused"
        );
    }
}

#[test]
fn a_clear_write_needs_no_source() {
    let mut clear = step("");
    clear.page_publish.as_mut().unwrap().writes[0].operation = LivePageWriteOperation::Clear;
    let request = build_request(&clear, "workflow-1", "run-42", &TemplateContext::new())
        .expect("a clear resolves nothing");
    assert_eq!(request.writes[0].operation, LivePageWriteOperation::Clear);
    assert!(request.writes[0].value.is_null());
    assert!(crate::api::workflows::validate_step_required_fields(&clear).is_ok());
    let unsourced = step("");
    assert!(crate::api::workflows::validate_step_required_fields(&unsourced).is_err());
}

/// A page with one snapshot dataset `errors` holding `{"previous": true}`.
async fn page_with_snapshot() -> crate::AppState {
    let db = crate::db::Database::open_in_memory().unwrap();
    db.with_conn(|conn| {
        let now = "2026-01-01T00:00:00Z";
        conn.execute(
            "INSERT INTO live_pages(id, title, slug, created_at, updated_at) \
             VALUES ('page-e', 'Errors', 'errors', ?1, ?1)",
            [now],
        )?;
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at) \
             VALUES ('wf', 'wf', '{}', '[]', ?1, ?1)",
            [now],
        )?;
        conn.execute(
            "INSERT INTO workflow_runs (id, workflow_id, status, started_at) \
             VALUES ('run', 'wf', 'Running', ?1)",
            [now],
        )?;
        crate::db::live_pages::add_live_page_dataset(
            conn,
            "page-e",
            &crate::models::CreateLivePageDataset {
                name: "errors".into(),
                kind: crate::models::LivePageDatasetKind::Snapshot,
                initial: Some(serde_json::json!({"previous": true})),
                schema: None,
                max_points: None,
                max_age_days: None,
            },
        )?;
        Ok(())
    })
    .await
    .unwrap();
    crate::AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        )),
        std::sync::Arc::new(db),
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

async fn current_errors(state: &crate::AppState) -> serde_json::Value {
    state
        .db
        .with_read_conn(|conn| {
            let raw: String = conn.query_row(
                "SELECT current_json FROM live_page_datasets WHERE name = 'errors'",
                [],
                |row| row.get(0),
            )?;
            Ok(serde_json::from_str(&raw)?)
        })
        .await
        .unwrap()
}

fn agrege_exec(stdout: &str) -> WorkflowStep {
    WorkflowStep {
        name: "agrege".into(),
        step_type: StepType::Exec,
        exec_command: Some("cat".into()),
        exec_stdin: Some(stdout.into()),
        exec_timeout_secs: Some(30),
        ..WorkflowStep::default()
    }
}

fn publish_stdout() -> WorkflowStep {
    publish_from("steps.agrege.data.stdout")
}

fn publish_from(value_from: &str) -> WorkflowStep {
    let mut publish = step(value_from);
    let config = publish.page_publish.as_mut().unwrap();
    config.page_id = "page-e".into();
    config.writes[0].dataset = "errors".into();
    config.writes[0].operation = LivePageWriteOperation::Replace;
    publish
}

/// Runs the Exec step with the limit the runner would give it, then the
/// publish step reading its stdout.
async fn exec_then_publish(
    state: &crate::AppState,
    stdout: &str,
    limit: Option<usize>,
) -> StepOutcome {
    exec_then_publish_from(state, stdout, limit, "steps.agrege.data.stdout").await
}

async fn exec_then_publish_from(
    state: &crate::AppState,
    stdout: &str,
    limit: Option<usize>,
    value_from: &str,
) -> StepOutcome {
    let exec = agrege_exec(stdout);
    let publish = publish_from(value_from);
    let limit = limit.unwrap_or_else(|| {
        crate::workflows::exec_step::output_limit_for(&exec, &[exec.clone(), publish.clone()], &[])
    });
    let mut context = TemplateContext::new();
    run_recorded(&exec, limit, &mut context).await;
    execute_publish_page_data_step(&publish, "wf", "run", None, state, &context).await
}

/// Runs an Exec step and records it the way the runner does.
async fn run_recorded(
    exec: &WorkflowStep,
    limit: usize,
    context: &mut TemplateContext,
) -> StepResult {
    let dir = tempfile::tempdir().unwrap();
    let mut ran = crate::workflows::exec_step::execute_exec_step_with_output_limit(
        exec,
        &["cat".into()],
        dir.path().to_str().unwrap(),
        &TemplateContext::new(),
        limit,
        None,
    )
    .await
    .result;
    assert_eq!(ran.status, RunStatus::Success, "{}", ran.output);
    crate::workflows::runner::record_step_completion(exec, &mut ran, context, None);
    ran
}

/// A JsonData result recorded the way the runner does.
fn record_json(name: &str, data: serde_json::Value, context: &mut TemplateContext) -> StepResult {
    let output =
        crate::workflows::step_output_format::format_step_output_simple(data, "OK", "data");
    record_output(name, StepType::JsonData, output, context)
}

/// A step result with this output, recorded the way the runner does.
fn record_output(
    name: &str,
    step_type: StepType,
    output: String,
    context: &mut TemplateContext,
) -> StepResult {
    let step = WorkflowStep {
        name: name.into(),
        step_type,
        ..WorkflowStep::default()
    };
    let mut result = StepResult {
        step_name: name.into(),
        status: RunStatus::Success,
        output,
        tokens_used: Some(0),
        duration_ms: 0,
        started_at: None,
        condition_result: None,
        envelope_detected: None,
        step_kind: None,
        step_agent: None,
        step_model: None,
        step_api_plugin_slug: None,
        step_api_endpoint_path: None,
        is_rollback: false,
        child_run_id: None,
        agent_provenance: None,
        native_tool_calls: Box::default(),
        cached_prompt_tokens: None,
        cache_write_prompt_tokens: None,
        last_activity: None,
        quota_wait: None,
        terminal_stop: None,
        output_bytes: None,
        output_truncated: None,
        output_preview: None,
    };
    crate::workflows::runner::record_step_completion(&step, &mut result, context, None);
    result
}

fn errors_document(min_bytes: usize) -> serde_json::Value {
    let mut items = Vec::new();
    let mut size = 0;
    while size < min_bytes {
        let item = serde_json::json!({"url": format!("/article/{}", items.len()), "status": 503, "count": 7});
        size += item.to_string().len() + 1;
        items.push(item);
    }
    serde_json::json!({"generated_at": "2026-10-07T13:00:00Z", "items": items})
}

/// KT-1105 — the 2026-10-07 case: a 191 KB JSON stdout cut at 100 KB used
/// to land on the page as a string; it is now refused and the page kept.
#[tokio::test]
async fn a_truncated_exec_stdout_is_refused_and_the_page_keeps_its_data() {
    let state = page_with_snapshot().await;
    let document = errors_document(191 * 1024).to_string();
    let outcome = exec_then_publish(&state, &document, Some(100 * 1024)).await;
    assert_eq!(outcome.result.status, RunStatus::Failed);
    assert!(
        outcome.result.output.contains("was truncated")
            && outcome.result.output.contains("keeps its previous data"),
        "{}",
        outcome.result.output
    );
    assert_eq!(
        current_errors(&state).await,
        serde_json::json!({"previous": true})
    );
}

/// The same 191 KB stdout, with the limit the runner gives a step a
/// publish reads, lands intact and as a JSON object.
#[tokio::test]
async fn a_large_exec_stdout_read_by_a_publish_lands_intact_as_json() {
    let state = page_with_snapshot().await;
    let document = errors_document(191 * 1024);
    let outcome = exec_then_publish(&state, &document.to_string(), None).await;
    assert_eq!(
        outcome.result.status,
        RunStatus::Success,
        "{}",
        outcome.result.output
    );
    assert_eq!(current_errors(&state).await, document);
}

#[tokio::test]
async fn a_stdout_beyond_the_publish_limit_is_refused_not_cut() {
    let state = page_with_snapshot().await;
    let document = errors_document(crate::workflows::exec_step::MAX_PUBLISH_OUTPUT_BYTES + 1024);
    let outcome = exec_then_publish(&state, &document.to_string(), None).await;
    assert_eq!(outcome.result.status, RunStatus::Failed);
    assert!(
        outcome.result.output.contains("limit 2 MiB"),
        "{}",
        outcome.result.output
    );
    assert_eq!(
        current_errors(&state).await,
        serde_json::json!({"previous": true})
    );
}

#[tokio::test]
async fn an_invalid_json_stdout_is_refused_and_the_page_keeps_its_data() {
    let state = page_with_snapshot().await;
    let outcome = exec_then_publish(&state, "{\"items\": [1, 2", None).await;
    assert_eq!(outcome.result.status, RunStatus::Failed);
    assert!(
        outcome.result.output.contains("does not parse"),
        "{}",
        outcome.result.output
    );
    assert_eq!(
        current_errors(&state).await,
        serde_json::json!({"previous": true})
    );
}

/// A stored output from before the flag existed still carries the marker.
#[test]
fn a_marker_without_the_flag_is_still_refused() {
    let mut context = TemplateContext::new();
    context.set_step_output(
        "agrege",
        &crate::workflows::step_output_format::format_step_output_simple(
            serde_json::json!({
                "exit_code": 0,
                "stdout": "{\"items\": [1\n\n[... output tronqué — limite 100 KB ...]",
            }),
            "OK",
            "exit 0",
        ),
    );
    context.set_step_kind("agrege", Some("Exec"));
    let error = build_request(&publish_stdout(), "wf", "run", &context)
        .expect_err("a truncated stdout is never published");
    assert!(error.to_string().contains("was truncated"), "{error}");
}

#[test]
fn a_plain_text_stdout_is_still_published_as_text() {
    let mut context = TemplateContext::new();
    context.set_step_output(
        "agrege",
        &crate::workflows::step_output_format::format_step_output_simple(
            serde_json::json!({"exit_code": 0, "stdout": "all green\n"}),
            "OK",
            "exit 0",
        ),
    );
    context.set_step_kind("agrege", Some("Exec"));
    let request = build_request(&publish_stdout(), "wf", "run", &context).unwrap();
    assert_eq!(request.writes[0].value, "all green\n");
}

/// The `previous_step` alias, bare or templated, gets the same 2 MiB limit
/// and lands intact.
#[tokio::test]
async fn a_large_stdout_read_as_previous_step_lands_intact() {
    let document = errors_document(191 * 1024);
    for value_from in ["previous_step.data.stdout", "{{previous_step.data.stdout}}"] {
        let state = page_with_snapshot().await;
        let outcome = exec_then_publish_from(&state, &document.to_string(), None, value_from).await;
        assert_eq!(
            outcome.result.status,
            RunStatus::Success,
            "{value_from}: {}",
            outcome.result.output
        );
        assert_eq!(current_errors(&state).await, document, "{value_from}");
    }
}

/// The sink is general: a business object carrying fields named like the
/// Exec flags publishes as is, whether its producer is recorded or not.
#[test]
fn exec_flags_on_a_non_exec_object_are_plain_data() {
    let business = serde_json::json!({
        "stdout": "{\"cut",
        "stdout_truncated": true,
        "stderr_truncated": true,
    });
    for recorded in [true, false] {
        let mut context = TemplateContext::new();
        if recorded {
            record_json("shape", business.clone(), &mut context);
        } else {
            context.set_step_output(
                "shape",
                &crate::workflows::step_output_format::format_step_output_simple(
                    business.clone(),
                    "OK",
                    "shaped",
                ),
            );
        }
        for value_from in [
            "steps.shape.data",
            "steps.shape.data.stdout",
            "previous_step.data",
        ] {
            let request = build_request(&publish_from(value_from), "wf", "run", &context)
                .unwrap_or_else(|error| panic!("{value_from} ({recorded}): {error}"));
            let expected = if value_from.ends_with(".stdout") {
                business["stdout"].clone()
            } else {
                business.clone()
            };
            assert_eq!(
                request.writes[0].value, expected,
                "{value_from} ({recorded})"
            );
        }
    }
}

/// A Goto loop: list order says `previous_step` is the JsonData step, but
/// the step that really ran last is a truncated Exec; the publish refuses.
#[tokio::test]
async fn previous_step_follows_the_run_not_the_list() {
    let state = page_with_snapshot().await;
    let exec = agrege_exec(&errors_document(191 * 1024).to_string());
    let publish = publish_from("previous_step.data.stdout");
    // Listed order: agrege, shape, publish (agrege loops back via Goto).
    let shape = WorkflowStep {
        name: "shape".into(),
        step_type: StepType::JsonData,
        ..WorkflowStep::default()
    };
    let listed = [exec.clone(), shape, publish.clone()];
    let limit = crate::workflows::exec_step::output_limit_for(&exec, &listed, &[]);
    assert_eq!(limit, 100 * 1024, "list order does not predict the jump");
    let mut context = TemplateContext::new();
    record_json("shape", serde_json::json!({"stdout": "fine"}), &mut context);
    run_recorded(&exec, limit, &mut context).await;
    let outcome =
        execute_publish_page_data_step(&publish, "wf", "run", None, &state, &context).await;
    assert_eq!(outcome.result.status, RunStatus::Failed);
    assert!(
        outcome.result.output.contains("was truncated"),
        "{}",
        outcome.result.output
    );
    assert_eq!(
        current_errors(&state).await,
        serde_json::json!({"previous": true})
    );
}

/// A producer the context cannot name fails closed on the Exec shape.
#[tokio::test]
async fn an_unrecorded_exec_shape_is_still_checked() {
    let state = page_with_snapshot().await;
    let exec = agrege_exec(&errors_document(191 * 1024).to_string());
    let mut recorded = TemplateContext::new();
    let result = run_recorded(&exec, 100 * 1024, &mut recorded).await;
    let mut context = TemplateContext::new();
    context.set_step_output("agrege", &result.output);
    for value_from in ["steps.agrege.data.stdout", "previous_step.data.stdout"] {
        let outcome = execute_publish_page_data_step(
            &publish_from(value_from),
            "wf",
            "run",
            None,
            &state,
            &context,
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed, "{value_from}");
    }
    assert_eq!(
        current_errors(&state).await,
        serde_json::json!({"previous": true})
    );
}

/// A resumed run replays its stored results: the provenance survives.
#[tokio::test]
async fn a_resumed_run_keeps_the_provenance() {
    let state = page_with_snapshot().await;
    let exec = agrege_exec(&errors_document(191 * 1024).to_string());
    let mut live = TemplateContext::new();
    let shape = record_json("shape", serde_json::json!({"stdout": "fine"}), &mut live);
    let ran = run_recorded(&exec, 100 * 1024, &mut live).await;
    let stored: Vec<StepResult> =
        serde_json::from_str(&serde_json::to_string(&vec![shape, ran]).unwrap()).unwrap();
    let mut resumed = TemplateContext::new();
    crate::workflows::runner::replay_prior_results(&mut resumed, &stored);
    assert_eq!(
        resumed.producer_kind("previous_step.data.stdout"),
        Some("Exec")
    );
    assert_eq!(resumed.producer_kind("steps.shape.data"), Some("JsonData"));
    for value_from in ["previous_step.data.stdout", "steps.agrege.data.stdout"] {
        let outcome = execute_publish_page_data_step(
            &publish_from(value_from),
            "wf",
            "run",
            None,
            &state,
            &resumed,
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed, "{value_from}");
    }
    assert_eq!(
        current_errors(&state).await,
        serde_json::json!({"previous": true})
    );
}

/// A truncated Exec, then an Agent answering in plain text: `previous_step`
/// no longer holds the Exec's data, live or after a resume.
#[tokio::test]
async fn a_plain_text_step_after_a_truncated_exec_publishes_nothing() {
    let state = page_with_snapshot().await;
    let exec = agrege_exec(&errors_document(191 * 1024).to_string());
    let mut live = TemplateContext::new();
    let ran = run_recorded(&exec, 100 * 1024, &mut live).await;
    let said = record_output(
        "advise",
        StepType::Agent,
        "Looks fine to me.".into(),
        &mut live,
    );
    let stored: Vec<StepResult> =
        serde_json::from_str(&serde_json::to_string(&vec![ran, said]).unwrap()).unwrap();
    let mut resumed = TemplateContext::new();
    crate::workflows::runner::replay_prior_results(&mut resumed, &stored);
    for (label, context) in [("live", &live), ("resumed", &resumed)] {
        let outcome = execute_publish_page_data_step(
            &publish_from("previous_step.data.stdout"),
            "wf",
            "run",
            None,
            &state,
            context,
        )
        .await;
        assert_eq!(outcome.result.status, RunStatus::Failed, "{label}");
        assert!(
            outcome
                .result
                .output
                .contains("Unknown typed Artifact data source"),
            "{label}: {}",
            outcome.result.output
        );
    }
    assert_eq!(
        current_errors(&state).await,
        serde_json::json!({"previous": true})
    );
}

/// A step run again without an envelope drops its earlier structured data.
#[test]
fn a_rerun_without_an_envelope_drops_the_step_s_old_data() {
    let mut context = TemplateContext::new();
    record_json("shape", serde_json::json!({"rows": [1]}), &mut context);
    record_output("shape", StepType::Agent, "plain".into(), &mut context);
    assert!(context.resolve_value("steps.shape.data").is_none());
    assert!(context.resolve_value("previous_step.data").is_none());
    let error = build_request(&publish_from("steps.shape.data"), "wf", "run", &context)
        .expect_err("no stale data is published");
    assert!(
        error
            .to_string()
            .contains("Unknown typed Artifact data source"),
        "{error}"
    );
}
