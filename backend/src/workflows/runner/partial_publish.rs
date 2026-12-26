//! KT-718 — salvage independent Artifact data without continuing the workflow.
use super::{
    reads_step_shadows, record_side_effect_intent, refresh_step_shadows,
    UNCERTAIN_SIDE_EFFECT_STATE_KEY,
};
use crate::models::{
    LivePageWriteOperation, PublishLivePageRequest, RunStatus, StepType, Workflow, WorkflowRun,
};
use crate::workflows::{
    publish_page_step,
    template::{self, TemplateContext},
};
use crate::AppState;
use anyhow::Result;
use tokio::time::Instant;

pub(super) const REPORT: &str = "__kronn.artifact_publication";

#[derive(serde::Serialize)]
struct Publication<'a> {
    step: &'a str,
    published: Vec<String>,
    missing: Vec<String>,
    refused: Vec<String>,
}

// Failed steps also populate the template context. Their error output, and
// even a fallback on one of their fields, must never become published data.
fn available(path: &str, run: &WorkflowRun, context: &TemplateContext) -> bool {
    let path = path.split_once("??").map_or(path, |(key, _)| key.trim());
    if path.starts_with("previous_step.") {
        return false;
    }
    if let Some(key) = path.strip_prefix("steps.") {
        // Match TemplateContext::producer_kind. The longest step name
        // wins, and max_by_key takes its last execution after a Goto.
        let Some(source) = run
            .step_results
            .iter()
            .filter(|r| {
                key.strip_prefix(&r.step_name)
                    .is_some_and(|suffix| suffix.starts_with('.'))
            })
            .max_by_key(|r| r.step_name.len())
        else {
            return false;
        };
        if source.is_rollback || source.status != RunStatus::Success {
            return false;
        }
    }
    // An error output can also set an indirect source via a marker.
    // Look up its last writer only for paths in those two namespaces.
    if let Some((namespace @ ("state" | "artifacts"), key)) = path.split_once('.') {
        for result in run.step_results.iter().rev() {
            let (artifacts, state) = template::extract_step_markers(result.answer());
            let entries = if namespace == "state" {
                state
            } else {
                artifacts
            };
            if entries.contains_key(key) {
                if result.status != RunStatus::Success || result.is_rollback {
                    return false;
                }
                break;
            }
        }
    }
    context.resolve_value(path).is_some()
}

fn template_ready(raw: &str, run: &WorkflowRun, context: &TemplateContext) -> bool {
    template::placeholders(raw)
        .is_ok_and(|paths| paths.iter().all(|(path, _)| available(path, run, context)))
}

/// Keep the failed step as the last regular result for retry and compensation.
/// Only the publication ledger and a list of dataset names record this pass.
pub(super) async fn after_failure(
    state: &AppState,
    workflow: &Workflow,
    run: &mut WorkflowRun,
    context: &mut TemplateContext,
    failed: usize,
    cancel: &tokio_util::sync::CancellationToken,
    deadline: Instant,
) -> Result<()> {
    let mut reports = Vec::new();
    for (index, step) in workflow.steps.iter().enumerate().skip(failed + 1) {
        // A step we did not execute may have stopped or redirected the
        // workflow. Never guess which side of that decision to publish.
        if (index > failed + 1 && !workflow.steps[index - 1].on_result.is_empty())
            || step.step_type == StepType::Gate
            || cancel.is_cancelled()
            || Instant::now() >= deadline
        {
            break;
        }
        if step.step_type != StepType::PublishPageData
            || run.step_results.iter().any(|r| r.step_name == step.name)
        {
            continue;
        }
        let Some(config) = &step.page_publish else {
            continue;
        };
        if reads_step_shadows(workflow, step) {
            if !crate::workflows::shadow::wait_for_run_shadows_until(state, &run.id, deadline).await
            {
                break;
            }
            refresh_step_shadows(state, workflow, run, context).await;
        }
        let started = std::time::Instant::now();
        let mut report = Publication {
            step: &step.name,
            published: vec![],
            missing: vec![],
            refused: vec![],
        };
        let target_ready = template_ready(&config.page_id, run, context);
        let mut writes = Vec::new();
        for (position, write) in config.writes.iter().enumerate() {
            // Clear has no independent source to salvage.
            if write.operation == LivePageWriteOperation::Clear {
                report.refused.push(write.dataset.clone());
                continue;
            }
            let ready = target_ready
                && publish_page_step::typed_source_key(&write.value_from)
                    .is_ok_and(|path| available(path, run, context))
                && [write.observed_at.as_deref(), write.dedupe_key.as_deref()]
                    .into_iter()
                    .flatten()
                    .all(|raw| template_ready(raw, run, context));
            if !ready {
                report.missing.push(write.dataset.clone());
                continue;
            }
            match publish_page_step::build_write(write, position, &run.id, context) {
                Ok(value) => writes.push(value),
                Err(_) => report.refused.push(write.dataset.clone()),
            }
        }
        if !writes.is_empty() {
            // Journal before writing, as for a normally reached PublishPageData.
            // A terminal status won by another caller must stop publication.
            record_side_effect_intent(run, step, index, false)?;
            let snap = crate::db::workflows::RunProgressSnapshot::from_run(run);
            let accepted = state
                .db
                .with_conn(move |conn| crate::db::workflows::update_run_progress(conn, snap))
                .await?;
            if !accepted || cancel.is_cancelled() || Instant::now() >= deadline {
                run.state.remove(UNCERTAIN_SIDE_EFFECT_STATE_KEY);
                break;
            }
            let datasets: Vec<_> = writes.iter().map(|w| w.dataset.clone()).collect();
            let request = PublishLivePageRequest {
                workflow_id: Some(workflow.id.clone()),
                workflow_run_id: Some(run.id.clone()),
                writes,
            };
            let project = run.project_id.as_deref().or(workflow.project_id.as_deref());
            let outcome =
                publish_page_step::publish_request(step, request, project, state, context, started)
                    .await;
            run.state.remove(UNCERTAIN_SIDE_EFFECT_STATE_KEY);
            if outcome.result.status == RunStatus::Success {
                report.published = datasets;
            } else {
                report.refused.extend(datasets);
            }
        }
        reports.push(report);
        run.state
            .insert(REPORT.into(), serde_json::to_string(&reports)?);
    }
    Ok(())
}
