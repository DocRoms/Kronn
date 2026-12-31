//! Executor for `StepType::PublishPageData` (0.10.0).
//!
//! This is deliberately a typed sink: `value_from` resolves directly to a
//! `serde_json::Value`. It never stringifies an object/array through template
//! interpolation, which keeps chart data lossless and deterministic.

use std::time::Instant;

use anyhow::{anyhow, bail, Context, Result};
use chrono::{DateTime, Utc};

use crate::models::{
    LivePageWrite, LivePageWriteOperation, PublishLivePageRequest, RunStatus, StepResult,
    WorkflowStep,
};
use crate::AppState;

use super::steps::StepOutcome;
use super::template::TemplateContext;

pub async fn execute_publish_page_data_step(
    step: &WorkflowStep,
    workflow_id: &str,
    run_id: &str,
    run_project: Option<&str>,
    state: &AppState,
    context: &TemplateContext,
) -> StepOutcome {
    let started = Instant::now();
    let request = match build_request(step, workflow_id, run_id, context) {
        Ok(request) => request,
        Err(error) => return fail(step, started, error),
    };
    publish_request(step, request, run_project, state, context, started).await
}

/// Both ordinary and post-failure publications retain the same project check,
/// SQLite transaction, publication ledger and change notification.
pub async fn publish_request(
    step: &WorkflowStep,
    request: PublishLivePageRequest,
    run_project: Option<&str>,
    state: &AppState,
    context: &TemplateContext,
    started: Instant,
) -> StepOutcome {
    let page_id = match step.page_publish.as_ref() {
        Some(config) => match context.render_strict(&config.page_id) {
            Ok(value) if !value.trim().is_empty() => value,
            Ok(_) => return fail(step, started, "Artifact id/slug cannot be empty"),
            Err(error) => return fail(step, started, error),
        },
        None => return fail(step, started, "PublishPageData step missing `page_publish`"),
    };

    let literal = step
        .page_publish
        .as_ref()
        .is_some_and(|config| super::run_scope::is_literal(&config.page_id));
    let run_project = run_project.map(str::to_owned);
    let heavy = crate::api::live_pages::embedded_data_notice(
        request.writes.iter().map(|write| &write.value),
    );
    let db = state.db.clone();
    let page_for_db = page_id.clone();
    let result = match db
        .with_conn(move |conn| {
            let projects = super::run_scope::page_projects(conn, &page_for_db)?;
            if projects.iter().any(|project| {
                !super::run_scope::target_allowed(
                    project.as_deref(),
                    run_project.as_deref(),
                    literal,
                )
            }) {
                anyhow::bail!("Artifact '{page_for_db}' is outside this run's project");
            }
            crate::db::live_pages::publish_live_page(conn, &page_for_db, &request)
        })
        .await
    {
        Ok(result) => result,
        Err(error) => {
            return fail(
                step,
                started,
                format!("Artifact publication failed: {error}"),
            )
        }
    };
    crate::api::live_pages::announce_page_data_changed(state, &result);

    let summary = format!(
        "Artifact '{}' published at data revision {} ({} changed, {} unchanged, {} point(s) added)",
        page_id,
        result.data_revision,
        result.changed_datasets.len(),
        result.unchanged_datasets.len(),
        result.points_added
    ) + &heavy.map_or(String::new(), |notice| format!(". {notice}"));
    let payload = match serde_json::to_value(&result) {
        Ok(value) => value,
        Err(error) => return fail(step, started, error),
    };
    succeed(step, started, payload, summary)
}

pub fn build_request(
    step: &WorkflowStep,
    workflow_id: &str,
    run_id: &str,
    context: &TemplateContext,
) -> Result<PublishLivePageRequest> {
    let config = step
        .page_publish
        .as_ref()
        .ok_or_else(|| anyhow!("PublishPageData step missing `page_publish`"))?;
    if config.writes.is_empty() {
        bail!("PublishPageData requires at least one dataset write");
    }

    let mut writes = Vec::with_capacity(config.writes.len());
    for (index, write) in config.writes.iter().enumerate() {
        writes.push(build_write(write, index, run_id, context)?);
    }

    Ok(PublishLivePageRequest {
        workflow_id: Some(workflow_id.to_string()),
        workflow_run_id: Some(run_id.to_string()),
        writes,
    })
}

/// Use the original write index even when other sources are unavailable.
/// Append deduplication must agree with a later retry of the full step.
pub fn build_write(
    write: &crate::models::PublishPageDataWrite,
    index: usize,
    run_id: &str,
    context: &TemplateContext,
) -> Result<LivePageWrite> {
    if write.dataset.trim().is_empty() {
        bail!("Artifact dataset name cannot be empty");
    }
    let value = if write.operation == LivePageWriteOperation::Clear {
        serde_json::Value::Null
    } else {
        let key = typed_source_key(&write.value_from)?;
        let value = context
            .resolve_value(key)
            .ok_or_else(|| anyhow!("Unknown typed Artifact data source '{key}'"))?;
        if from_exec(key, &value, context) {
            exec_value(write.dataset.trim(), key, value, context)?
        } else {
            value
        }
    };
    let observed_at = write
        .observed_at
        .as_deref()
        .map(|template| {
            let rendered = context.render_strict(template)?;
            DateTime::parse_from_rfc3339(&rendered)
                .map(|value| value.with_timezone(&Utc))
                .with_context(|| format!("Invalid Artifact observed_at '{rendered}'"))
        })
        .transpose()?;
    let dedupe_key = match write.dedupe_key.as_deref() {
        Some(template) => Some(context.render_strict(template)?),
        None if write.operation == LivePageWriteOperation::Append => {
            Some(format!("{run_id}:{index}"))
        }
        None => None,
    };
    Ok(LivePageWrite {
        dataset: write.dataset.trim().to_string(),
        operation: write.operation,
        value,
        observed_at,
        dedupe_key,
        key_field: write.key_field.clone(),
    })
}

/// Whether a value is Exec output, from what the run actually recorded: the
/// producing step's type, or, when it is unknown, the Exec envelope shape.
fn from_exec(key: &str, value: &serde_json::Value, context: &TemplateContext) -> bool {
    let path = key.split_once("??").map_or(key, |(path, _)| path).trim();
    if let Some(kind) = context.producer_kind(path) {
        return kind == "Exec";
    }
    match value {
        serde_json::Value::Object(_) => is_exec_data(value),
        _ => path
            .rsplit_once('.')
            .and_then(|(parent, _)| context.resolve_value(parent))
            .is_some_and(|parent| is_exec_data(&parent)),
    }
}

/// The `data` of an Exec envelope: its four keys and the optional flags.
fn is_exec_data(value: &serde_json::Value) -> bool {
    const KEYS: [&str; 4] = ["exit_code", "stdout", "stderr", "duration_ms"];
    const FLAGS: [&str; 3] = ["stdout_truncated", "stderr_truncated", "stdout_file"];
    value.as_object().is_some_and(|map| {
        KEYS.iter().all(|key| map.contains_key(*key))
            && map
                .keys()
                .all(|key| KEYS.contains(&key.as_str()) || FLAGS.contains(&key.as_str()))
    })
}

/// Refuses a value an Exec step truncated, and parses an Exec stdout that
/// holds JSON so the page gets the document itself, not a string of it.
fn exec_value(
    dataset: &str,
    key: &str,
    value: serde_json::Value,
    context: &TemplateContext,
) -> Result<serde_json::Value> {
    let path = key.split_once("??").map_or(key, |(path, _)| path).trim();
    let flagged = |flag: &str| {
        context
            .resolve_value(flag)
            .is_some_and(|value| value == serde_json::Value::Bool(true) || value == "true")
    };
    let truncated = match &value {
        serde_json::Value::String(text) => {
            text.contains(super::exec_step::TRUNCATION_MARKER_PREFIX)
                || text.contains(super::exec_step::LEGACY_TRUNCATION_MARKER_PREFIX)
                || flagged(&format!("{path}_truncated"))
        }
        serde_json::Value::Object(map) => ["stdout_truncated", "stderr_truncated"]
            .iter()
            .any(|flag| map.get(*flag) == Some(&serde_json::Value::Bool(true))),
        _ => false,
    };
    if truncated {
        bail!(
            "Dataset '{dataset}': `{path}` was truncated by its Exec step (limit {} MiB when a \
             PublishPageData step reads it); not published, the page keeps its previous data. \
             Publish from the script (POST /api/pages/{{id}}/publish) or reduce the output",
            super::exec_step::MAX_PUBLISH_OUTPUT_BYTES / (1024 * 1024)
        );
    }
    let serde_json::Value::String(text) = &value else {
        return Ok(value);
    };
    let trimmed = text.trim();
    if !path.ends_with(".stdout") || !(trimmed.starts_with('{') || trimmed.starts_with('[')) {
        return Ok(value);
    }
    serde_json::from_str(trimmed).map_err(|error| {
        anyhow!(
            "Dataset '{dataset}': `{path}` looks like JSON but does not parse ({error}); \
             not published, the page keeps its previous data"
        )
    })
}

pub fn typed_source_key(source: &str) -> Result<&str> {
    let source = source.trim();
    if let Some(inner) = source
        .strip_prefix("{{")
        .and_then(|value| value.strip_suffix("}}"))
    {
        let key = inner.trim();
        if key.is_empty() || key.contains("{{") || key.contains("}}") {
            bail!("Invalid typed Artifact data source '{source}'");
        }
        return Ok(key);
    }
    if source.is_empty() || source.contains("{{") || source.contains("}}") {
        bail!("Artifact `value_from` must be one typed context path, not mixed text");
    }
    Ok(source)
}

fn succeed(
    step: &WorkflowStep,
    started: Instant,
    payload: serde_json::Value,
    summary: String,
) -> StepOutcome {
    let output = super::step_output_format::format_step_output_simple(payload, "OK", &summary);
    let condition_action = super::steps::evaluate_conditions(&step.on_result, &output);
    let condition_result = condition_action
        .as_ref()
        .map(|action| action.result_label());
    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            status: RunStatus::Success,
            output,
            tokens_used: Some(0),
            duration_ms: started.elapsed().as_millis() as u64,
            started_at: None,
            condition_result,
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
        },
        condition_action,
    }
}

fn fail(step: &WorkflowStep, started: Instant, error: impl std::fmt::Display) -> StepOutcome {
    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            status: RunStatus::Failed,
            output: error.to_string(),
            tokens_used: Some(0),
            duration_ms: started.elapsed().as_millis() as u64,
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
        },
        condition_action: None,
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "publish_page_step_engine_tests_fixture.rs"]
mod engine_tests_fixture;

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::engine_tests_fixture::step;
    use super::*;
    use crate::models::{
        PublishPageDataConfig, PublishPageDataWrite, StepType, TransformDataConfig,
        TransformDataField, TransformDataOperation, WorkflowStep,
    };

    #[test]
    fn request_preserves_typed_json_and_defaults_idempotency_key() {
        let mut context = TemplateContext::new();
        let envelope = super::super::step_output_format::format_step_output_simple(
            serde_json::json!({"series": [{"value": 12}, {"value": 19}]}),
            "OK",
            "fixture",
        );
        context.set_step_output("fetch", &envelope);

        let request = build_request(
            &step("{{steps.fetch.data.series}}"),
            "workflow-1",
            "run-42",
            &context,
        )
        .expect("typed request");

        assert!(request.writes[0].value.is_array());
        assert_eq!(request.writes[0].value[1]["value"], 19);
        assert_eq!(request.writes[0].dedupe_key.as_deref(), Some("run-42:0"));
    }

    #[test]
    fn provenance_can_be_published_as_a_typed_value() {
        use crate::models::{
            AgentType, ModelTier, WorkflowAgentAttempt, WorkflowAgentAttemptRole,
            WorkflowAgentProvenance,
        };
        let mut context = TemplateContext::new();
        context.set_step_provenance(
            "advise",
            Some(&WorkflowAgentProvenance {
                attempts: vec![WorkflowAgentAttempt {
                    id: 1,
                    role: WorkflowAgentAttemptRole::Initial,
                    retry: 1,
                    agent: AgentType::LiteLlm,
                    tier: ModelTier::Default,
                    connection_id: None,
                    requested_model: None,
                    resolved_model: Some("claude-sonnet-4-6".into()),
                    preflight_warning: None,
                    model_applied: None,
                    observed_models: vec![],
                    format_fallback: false,
                    npx_fallback_command: None,
                    npx_fallback_version: None,
                    started_at: chrono::Utc::now(),
                    duration_ms: 1,
                    succeeded: true,
                    cached_prompt_tokens: None,
                    cache_write_prompt_tokens: None,
                    session_id: None,
                    cost_usd: None,
                    cost_unknown_reason: None,
                    tokens_used: None,
                }],
                selected_attempt: Some(1),
                fallbacks: Vec::new(),
                output_notices: None,
            }),
        );
        let request = build_request(
            &step("steps.advise.provenance"),
            "workflow-1",
            "run-7",
            &context,
        )
        .expect("typed provenance");
        assert_eq!(request.writes[0].value["agent"], "LiteLlm");
        assert_eq!(request.writes[0].value["model"], "claude-sonnet-4-6");
    }

    /// The rows and merge a step with a merged shadow and an identical one
    /// left behind (KT-1694), summarized the way the runner hands them on.
    fn shadows_summary_of_a_merged_and_an_identical_shadow() -> serde_json::Value {
        use crate::db::step_shadows::StepShadowRow;
        use crate::models::{AgentType, ShadowAgent, StepShadow};
        use crate::workflows::shadow::{ExecutionIdentity, ShadowStatus};
        use crate::workflows::shadow_merge::{
            ExecutionContribution, MergePoint, MergeStatus, PointVerdict, ShadowMergeReport,
        };

        let row = |shadow_id: &str, agent: &str, output: &str| StepShadowRow {
            run_id: "run-9".into(),
            result_index: 0,
            step_name: "advise".into(),
            shadow_id: shadow_id.into(),
            label: shadow_id.to_uppercase(),
            status: ShadowStatus::Success,
            identity: ExecutionIdentity {
                agent: agent.into(),
                ..Default::default()
            },
            output: output.into(),
            tokens_used: Some(1_000),
            duration_ms: Some(2_000),
            cost_usd: None,
            cost_unknown_reason: None,
            model: Some("a-model".into()),
            stopped: None,
            started_at: "2026-11-11T10:00:00Z".into(),
            finished_at: Some("2026-11-11T10:00:02Z".into()),
        };
        let rows = vec![
            row("", "ClaudeCode", "{\"cause\": \"origin\"}"),
            row("argon", "LiteLlm", "SECRET argon output"),
            row("qwen", "ClaudeCode", "{\"cause\": \"origin\"}"),
        ];
        let argon = StepShadow {
            id: "argon".into(),
            agent: Some(ShadowAgent {
                agent: AgentType::LiteLlm,
                model: None,
                connection_id: None,
                reasoning_effort: None,
            }),
            ..Default::default()
        };
        let qwen = StepShadow {
            id: "qwen".into(),
            ..Default::default()
        };
        let advise = WorkflowStep {
            name: "advise".into(),
            shadows: vec![argon, qwen],
            ..WorkflowStep::default()
        };
        let point = |verdict, found_by: &[&str]| MergePoint {
            id: "p".into(),
            summary: "SECRET point".into(),
            text: None,
            found_by: found_by.iter().map(|s| s.to_string()).collect(),
            verdict,
            verified: true,
            evidence: None,
            reason: None,
            duplicate_of: None,
        };
        let merge = ShadowMergeReport {
            status: MergeStatus::Merged,
            selected: vec!["argon".into()],
            contributors: vec!["argon".into()],
            points: vec![
                point(PointVerdict::Kept, &["main", "shadow:argon"]),
                point(PointVerdict::Kept, &["shadow:argon"]),
            ],
            contributions: vec![ExecutionContribution {
                execution: "shadow:argon".into(),
                kept: 1,
                unique: 1,
                duplicate: 1,
                dropped_unverified: 0,
            }],
            merged_output: "SECRET merged".into(),
            ..Default::default()
        };
        let mut result = StepResult {
            step_name: "advise".into(),
            status: RunStatus::Success,
            output: "SECRET merged".into(),
            tokens_used: Some(1_500),
            duration_ms: 3_000,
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
        result.step_name = advise.name.clone();
        super::super::shadow_summary::summarize(&advise, &rows, Some(&merge), &result)
    }

    #[test]
    fn the_shadows_of_a_step_can_be_published_into_a_page_dataset() {
        let summary = shadows_summary_of_a_merged_and_an_identical_shadow();
        let mut context = TemplateContext::new();
        context.set_step_shadows("advise", &summary.to_string());

        // Whole, as `value_from: steps.advise.shadows`, and in the braces form.
        for source in ["steps.advise.shadows", "{{steps.advise.shadows}}"] {
            let request = build_request(&step(source), "workflow-1", "run-9", &context)
                .unwrap_or_else(|error| panic!("{source}: {error}"));
            assert_eq!(request.writes[0].value, summary, "{source}");
        }
        let value = build_request(
            &step("steps.advise.shadows"),
            "workflow-1",
            "run-9",
            &context,
        )
        .unwrap()
        .writes[0]
            .value
            .clone();
        assert_eq!(value["step"], "advise");
        assert_eq!(value["executions"].as_array().unwrap().len(), 3);
        assert_eq!(value["merge"]["status"], "merged");
        assert_eq!(value["merge"]["included"], serde_json::json!(["argon"]));
        assert_eq!(
            value["determinism"],
            serde_json::json!({"identical_runs": 2, "distinct_outputs": 1})
        );
        assert!(!value.to_string().contains("SECRET"), "{value}");

        // A part of it, typed: the merge block alone, or one execution's status.
        let merge = build_request(
            &step("steps.advise.shadows.merge"),
            "workflow-1",
            "run-9",
            &context,
        )
        .unwrap();
        assert_eq!(merge.writes[0].value["points"]["unique"], 1);
        let status = build_request(
            &step("steps.advise.shadows.executions.1.status"),
            "workflow-1",
            "run-9",
            &context,
        )
        .unwrap();
        assert_eq!(status.writes[0].value, "success");
    }

    #[test]
    fn a_step_without_shadows_publishes_an_empty_summary() {
        let mut context = TemplateContext::new();
        context.set_step_shadows(
            "advise",
            &super::super::shadow_summary::none("advise").to_string(),
        );
        let request = build_request(
            &step("steps.advise.shadows"),
            "workflow-1",
            "run-9",
            &context,
        )
        .unwrap();
        assert_eq!(request.writes[0].value["executions"], serde_json::json!([]));
        assert!(request.writes[0].value["merge"].is_null());
    }

    #[test]
    fn mixed_text_source_is_rejected_instead_of_stringifying_json() {
        let context = TemplateContext::new();
        let error = build_request(
            &step("prefix {{steps.fetch.data}}"),
            "workflow-1",
            "run-42",
            &context,
        )
        .expect_err("mixed interpolation must fail");
        assert!(error.to_string().contains("one typed context path"));
    }

    #[tokio::test]
    async fn collect_transform_publish_contract_remains_typed() {
        let mut context = TemplateContext::new();
        let collected = super::super::step_output_format::format_step_output_simple(
            serde_json::json!({
                "sources": {
                    "adobe": { "requests": 1240 },
                    "errors": { "items": [{"count": 2}, {"count": 3}] }
                },
                "meta": { "succeeded": 2, "failed": 0 }
            }),
            "OK",
            "Collected 2/2 Quick API source(s)",
        );
        context.set_step_output("collect", &collected);

        let transform = WorkflowStep {
            name: "shape".into(),
            step_type: StepType::TransformData,
            transform_data: Some(TransformDataConfig {
                input_from: "steps.collect.data".into(),
                fields: vec![
                    TransformDataField {
                        target: "summary.requests".into(),
                        source: "$.sources.adobe.requests".into(),
                        operation: TransformDataOperation::Copy,
                        fallback: None,
                        value_type: None,
                    },
                    TransformDataField {
                        target: "summary.errors".into(),
                        source: "$.sources.errors.items[*].count".into(),
                        operation: TransformDataOperation::Sum,
                        fallback: None,
                        value_type: None,
                    },
                ],
            }),
            ..WorkflowStep::default()
        };
        let transformed =
            super::super::transform_data_step::execute_transform_data_step(&transform, &context)
                .await;
        assert_eq!(transformed.result.status, RunStatus::Success);
        context.set_step_output("shape", &transformed.result.output);

        let request = build_request(
            &step("steps.shape.data.summary"),
            "workflow-1",
            "run-42",
            &context,
        )
        .expect("typed Page request");
        assert_eq!(
            request.writes[0].value,
            serde_json::json!({"requests": 1240, "errors": 5.0})
        );
    }

    /// B4-01 — a rendered page id or slug outside the run's project is
    /// refused before anything is written.
    #[tokio::test]
    async fn a_rendered_page_outside_the_run_s_project_is_refused() {
        let db = crate::db::Database::open_in_memory().unwrap();
        db.with_conn(|conn| {
            let now = "2026-01-01T00:00:00Z";
            for (id, project) in [("p", "p"), ("q", "q")] {
                conn.execute(
                    "INSERT INTO projects(id, name, path, created_at, updated_at) \
                     VALUES (?1, ?1, ?1, ?2, ?2)",
                    rusqlite::params![id, now],
                )?;
                conn.execute(
                    "INSERT INTO live_pages(id, project_id, title, slug, created_at, updated_at) \
                     VALUES (?1, ?2, ?1, ?3, ?4, ?4)",
                    rusqlite::params![format!("page-{id}"), project, format!("slug-{id}"), now],
                )?;
            }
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
            Ok(())
        })
        .await
        .unwrap();
        let state = crate::AppState::new_defaults(
            std::sync::Arc::new(tokio::sync::RwLock::new(
                crate::core::config::default_config(),
            )),
            std::sync::Arc::new(db),
            crate::DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let mut publish = step("steps.shape.data");
        publish.page_publish.as_mut().unwrap().page_id = "{{page}}".into();
        let mut context = TemplateContext::new();
        context.set_step_output(
            "shape",
            &super::super::step_output_format::format_step_output_simple(
                serde_json::json!({"value": 1}),
                "OK",
                "shaped",
            ),
        );
        for page in ["page-q", "slug-q"] {
            context.set("page", page);
            let outcome =
                execute_publish_page_data_step(&publish, "wf", "run", Some("p"), &state, &context)
                    .await;
            assert_eq!(outcome.result.status, RunStatus::Failed, "{page}");
            assert!(
                outcome.result.output.contains("outside this run's project"),
                "{page}: {}",
                outcome.result.output
            );
        }
        let revision: i64 = state
            .db
            .with_read_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT data_revision FROM live_pages WHERE id = 'page-q'",
                    [],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(revision, 0, "q's page is untouched");
        // A literal page id is the workflow author's choice, whatever its
        // project: it still publishes.
        state
            .db
            .with_conn(|conn| {
                crate::db::live_pages::add_live_page_dataset(
                    conn,
                    "page-q",
                    &crate::models::CreateLivePageDataset {
                        name: "latency".into(),
                        kind: crate::models::LivePageDatasetKind::TimeSeries,
                        initial: None,
                        schema: None,
                        max_points: None,
                        max_age_days: None,
                    },
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let mut literal = publish.clone();
        literal.page_publish.as_mut().unwrap().page_id = "page-q".into();
        let published =
            execute_publish_page_data_step(&literal, "wf", "run", Some("p"), &state, &context)
                .await;
        assert_eq!(
            published.result.status,
            RunStatus::Success,
            "{}",
            published.result.output
        );
        context.set("page", "page-p");
        let own =
            execute_publish_page_data_step(&publish, "wf", "run", Some("p"), &state, &context)
                .await;
        assert!(
            !own.result.output.contains("outside this run's project"),
            "{}",
            own.result.output
        );
    }
}
