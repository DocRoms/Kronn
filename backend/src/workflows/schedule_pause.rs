// KT-2339 — a scheduled workflow whose runs can only fail on their
// configuration is paused, its owner told once, instead of failing every tick.

use std::collections::HashMap;

use super::sub_workflow_step::{
    disabled_sub_workflow, foreach_check_applies, foreach_without_worktree, MissingWorktree,
};
use crate::models::{AutoDisableReason, RunStatus, Workflow, WorkflowRun};
use crate::AppState;

/// Scheduled runs in a row that fail on the same configuration cause before
/// the schedule is paused.
pub const PAUSE_AFTER_FAILED_RUNS: usize = 3;

/// Who the pause record names.
const PAUSED_BY: &str = "Kronn";

/// A configuration a run fails on every time, until a human changes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigCause {
    SubWorkflowForeachNeedsWorktree,
    SubWorkflowForeachNeedsProject,
    SubWorkflowChildDisabled,
}

impl ConfigCause {
    /// The code the interface words (`wf.autoDisabled.cause.<code>`).
    pub fn code(self) -> &'static str {
        use crate::models::launch_refusal::{
            CHILD_DISABLED, FOREACH_NEEDS_PROJECT, FOREACH_NEEDS_WORKTREE,
        };
        match self {
            Self::SubWorkflowForeachNeedsWorktree => FOREACH_NEEDS_WORKTREE,
            Self::SubWorkflowForeachNeedsProject => FOREACH_NEEDS_PROJECT,
            Self::SubWorkflowChildDisabled => CHILD_DISABLED,
        }
    }

    pub fn english(self) -> &'static str {
        match self {
            Self::SubWorkflowForeachNeedsWorktree => {
                "a SubWorkflow foreach step needs the workflow to run in a git worktree"
            }
            Self::SubWorkflowForeachNeedsProject => {
                "a SubWorkflow foreach step needs a git worktree, and the workflow has no project"
            }
            Self::SubWorkflowChildDisabled => "a sub-workflow it runs is disabled",
        }
    }

    pub fn fix(self) -> &'static str {
        match self {
            Self::SubWorkflowForeachNeedsWorktree => {
                "turn on « Require isolation » (workspace_config.require_isolation) in the \
                 workflow, then enable it again"
            }
            Self::SubWorkflowForeachNeedsProject => {
                "attach the workflow to a project, then enable it again"
            }
            Self::SubWorkflowChildDisabled => {
                "review and enable that sub-workflow, then enable this workflow again"
            }
        }
    }
}

impl From<MissingWorktree> for ConfigCause {
    fn from(missing: MissingWorktree) -> Self {
        match missing {
            MissingWorktree::NotRequested => Self::SubWorkflowForeachNeedsWorktree,
            MissingWorktree::NoProject => Self::SubWorkflowForeachNeedsProject,
        }
    }
}

/// The cause a scheduled run of `wf` would fail on before its first step
/// could help; `lookup` reads a workflow by id.
pub(crate) fn static_cause(
    wf: &Workflow,
    lookup: &dyn Fn(&str) -> Option<Workflow>,
) -> Option<ConfigCause> {
    if foreach_check_applies(wf) {
        if let Some((_, missing)) = foreach_without_worktree(wf) {
            return Some(missing.into());
        }
    }
    disabled_sub_workflow(wf, lookup).map(|_| ConfigCause::SubWorkflowChildDisabled)
}

/// [`static_cause`] read against the stored workflows.
pub(crate) async fn static_cause_now(
    state: &AppState,
    wf: &Workflow,
) -> anyhow::Result<Option<ConfigCause>> {
    let by_id = if runs_sub_workflows(wf) {
        workflows_by_id(state).await?
    } else {
        HashMap::new()
    };
    Ok(static_cause(wf, &|id| by_id.get(id).cloned()))
}

fn runs_sub_workflows(wf: &Workflow) -> bool {
    wf.steps
        .iter()
        .chain(wf.on_failure.iter())
        .any(|step| step.step_type == crate::models::StepType::SubWorkflow)
}

/// Every stored workflow, by id.
pub(crate) async fn workflows_by_id(state: &AppState) -> anyhow::Result<HashMap<String, Workflow>> {
    let all = state
        .db
        .with_read_conn(crate::db::workflows::list_workflows)
        .await?;
    Ok(all.into_iter().map(|wf| (wf.id.clone(), wf)).collect())
}

/// The configuration cause a finished run failed on, if it failed on one.
pub(crate) fn run_cause(run: &WorkflowRun) -> Option<ConfigCause> {
    if run.status != RunStatus::Failed {
        return None;
    }
    let foreach = super::sub_workflow_step::FOREACH_NEEDS_WORKTREE;
    run.step_results
        .iter()
        .any(|result| result.status == RunStatus::Failed && result.output.contains(foreach))
        .then_some(ConfigCause::SubWorkflowForeachNeedsWorktree)
}

/// The stored summary of a pause after failed runs; the interface parses it.
pub(crate) fn summary_after_runs(runs: usize, cause: ConfigCause) -> String {
    format!(
        "paused after {runs} scheduled runs failed: {}",
        cause.code()
    )
}

/// The stored summary of a pause before a run that could only fail.
pub(crate) fn summary_before_run(cause: ConfigCause) -> String {
    format!("paused before its scheduled run: {}", cause.code())
}

/// Pauses `wf`'s schedule and tells its owner, once: true when this call
/// paused it, false when it was already disabled.
pub async fn pause(state: &AppState, wf: &Workflow, cause: ConfigCause, summary: String) -> bool {
    let id = wf.id.clone();
    let paused = state
        .db
        .with_conn(move |conn| {
            crate::db::workflows::pause_workflow(
                conn,
                &id,
                AutoDisableReason::RepeatedFailure,
                PAUSED_BY,
                &summary,
            )
        })
        .await;
    match paused {
        Ok(true) => {
            tracing::warn!(
                workflow_id = %wf.id,
                cause = cause.code(),
                "scheduled workflow '{}' paused: {}",
                wf.name,
                cause.english()
            );
            crate::core::run_notify::notify_paused(state, &wf.name, cause.english(), cause.fix())
                .await;
            true
        }
        Ok(false) => false,
        Err(error) => {
            tracing::warn!(workflow_id = %wf.id, "could not pause the schedule: {error}");
            false
        }
    }
}

/// After a scheduled run: when it and the runs before it, up to
/// [`PAUSE_AFTER_FAILED_RUNS`], all failed on the same configuration cause,
/// the schedule is paused. Returns whether it was.
pub(crate) async fn after_scheduled_run(
    state: &AppState,
    wf: &Workflow,
    run: &WorkflowRun,
) -> bool {
    let Some(cause) = run_cause(run) else {
        return false;
    };
    // The same failure in a workflow with no project: a project is the fix.
    let named = match foreach_without_worktree(wf) {
        Some((_, MissingWorktree::NoProject)) => ConfigCause::SubWorkflowForeachNeedsProject,
        _ => cause,
    };
    let id = wf.id.clone();
    let recent = state
        .db
        .with_read_conn(move |conn| {
            // The listing strips step outputs, where the cause is read.
            let listed = crate::db::workflows::list_runs_paginated(
                conn,
                &id,
                Some(PAUSE_AFTER_FAILED_RUNS as u32),
                None,
            )?;
            let mut full = Vec::with_capacity(listed.len());
            for past in listed {
                if let Some(run) = crate::db::workflows::get_run(conn, &past.id)? {
                    full.push(run);
                }
            }
            Ok(full)
        })
        .await;
    let Ok(recent) = recent else {
        return false;
    };
    let same = recent.len() == PAUSE_AFTER_FAILED_RUNS
        && recent.iter().all(|past| run_cause(past) == Some(cause));
    if !same {
        return false;
    }
    pause(
        state,
        wf,
        named,
        summary_after_runs(PAUSE_AFTER_FAILED_RUNS, named),
    )
    .await
}
