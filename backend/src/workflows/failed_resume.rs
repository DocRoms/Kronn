//! KT-2088 — a Failed run resumed from its failed step, in the same run.
//!
//! A top-level run that stopped on one of its own steps keeps what a resume
//! needs (its worktree, artifacts, pinned definition, values and whole step
//! outputs) for `server.interrupted_worktree_ttl_days`. The resume replays that
//! step only: the earlier steps' outputs are reused, never recomputed. A
//! terminal stop (guard, budget, time limit, safety, cancellation), an owner's
//! rejection at a Gate or a compensation that ran is final.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::models::{ApiErrorCode, RunStatus, StepType, Workflow, WorkflowRun, WorkflowStep};

pub use crate::db::workflows::RESUMABLE_FAILURE_STATE_KEY;

/// What the key holds: the step the resume replays.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ResumableFailure {
    pub version: u8,
    pub step_name: String,
    pub step_type: String,
    pub failed_at: DateTime<Utc>,
    /// One id per failure: a resume, and its consent to replay an effect, are
    /// bound to the failure they read, never to a later one of the same run.
    #[serde(default)]
    pub occurrence: String,
}

/// Why a Failed run does not resume from its failed step: each one a typed code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FailedResumeRefusal {
    /// A sub-workflow child: its parent run is resumed instead.
    Child { parent_run_id: String },
    /// A batch fan-out keeps `/retry`.
    Batch,
    /// A guard, budget, time-limit or safety stop, or a cancellation.
    TerminalStop { reason: String },
    /// The owner rejected the run at a Gate.
    OwnerStop,
    /// Its `on_failure` compensation ran and undid the earlier steps.
    Compensated,
    /// It did not stop on a failed step of its own, or what it kept expired.
    NotResumable,
    /// Its worktree is gone: resuming would run in the main checkout.
    /// `branches` keep the commits the run made there.
    WorktreeGone { path: String, branches: Vec<String> },
    /// Other runs hold the workflow's concurrency limit; `reason` names them.
    LimitReached { reason: String },
    /// Its pinned definition is gone: the resume would read the live one.
    DefinitionGone,
    /// The failed step may already have had its external effect.
    UncertainEffect { step: String, step_type: String },
    /// The run failed again since the request read it: the request, and any
    /// consent it carries, is about an earlier failure.
    Stale,
    /// A confirmation of the failed step's effect that names no failure: it
    /// could be a consent given for an earlier one.
    OccurrenceRequired,
    /// An agent asked to replay an effect that may already have happened: only
    /// a human confirms that (owner's decision, 21/12).
    HumanConfirmationRequired,
    /// What a resume would run again cannot be told: the step in flight is not
    /// in the run's definition, or the record of its effect cannot be read.
    UnknownReplay { step: String },
}

impl FailedResumeRefusal {
    pub fn code(&self) -> ApiErrorCode {
        match self {
            Self::Child { .. } => ApiErrorCode::RunResumeChild,
            Self::Batch => ApiErrorCode::RunResumeBatch,
            Self::TerminalStop { .. } => ApiErrorCode::RunResumeTerminalStop,
            Self::OwnerStop => ApiErrorCode::RunResumeOwnerStop,
            Self::Compensated => ApiErrorCode::RunResumeCompensated,
            Self::NotResumable => ApiErrorCode::RunResumeNotResumable,
            Self::WorktreeGone { .. } => ApiErrorCode::RunResumeWorktreeGone,
            Self::LimitReached { .. } => ApiErrorCode::RunResumeLimitReached,
            Self::DefinitionGone => ApiErrorCode::RunResumeDefinitionGone,
            Self::UncertainEffect { .. } => ApiErrorCode::RunResumeUncertainEffect,
            Self::Stale => ApiErrorCode::RunResumeStale,
            Self::OccurrenceRequired => ApiErrorCode::RunResumeOccurrenceRequired,
            Self::HumanConfirmationRequired => ApiErrorCode::RunResumeHumanConfirmationRequired,
            Self::UnknownReplay { .. } => ApiErrorCode::RunResumeUnknownReplay,
        }
    }

    /// The sentence for agents and logs; the interface words the code itself.
    pub fn message(&self) -> String {
        match self {
            Self::Child { parent_run_id } => format!(
                "this run is a sub-workflow child: resume its parent run {parent_run_id} instead"
            ),
            Self::Batch => "a batch fan-out is not resumed: retry it (`/retry`)".into(),
            Self::TerminalStop { reason } => {
                format!("the run ended on a terminal stop, which a resume never bypasses: {reason}")
            }
            Self::OwnerStop => "the run was rejected at a Gate: that decision is final".into(),
            Self::Compensated => {
                "the run's on_failure compensation already ran and undid its earlier steps".into()
            }
            Self::NotResumable => "the run did not stop on a failed step of its own, or what a \
                 resume needs expired (server.interrupted_worktree_ttl_days)"
                .into(),
            Self::WorktreeGone { path, branches } => {
                let kept = if branches.is_empty() {
                    String::new()
                } else {
                    format!(". Its commits are kept on `{}`", branches.join("`, `"))
                };
                format!(
                    "worktree `{path}` no longer exists: refusing to resume in the main checkout{kept}"
                )
            }
            Self::LimitReached { reason } => reason.clone(),
            Self::DefinitionGone => "the run's pinned definition is gone: a resume would run \
                 the current one instead of the one the run started with"
                .into(),
            Self::UncertainEffect { step, step_type } => format!(
                "step '{step}' ({step_type}) may already have had its external effect: only a \
                 human confirms replaying it, from the run's view"
            ),
            Self::Stale => "the run failed again since this request read it: read it again, \
                 then resume the failure it shows now"
                .into(),
            Self::OccurrenceRequired => "confirming the effect of a failed step needs the \
                 failure it is about: pass failure_occurrence, the occurrence of the run's \
                 resumable failure"
                .into(),
            Self::HumanConfirmationRequired => "replaying a step whose external effect may \
                 already have happened is confirmed by a human only, from the run's view: an \
                 agent's resume never carries retry_uncertain_effect"
                .into(),
            Self::UnknownReplay { step } => format!(
                "which step a resume would run again cannot be told for '{step}' (not in the \
                 run's definition, a name two steps share, a compensation step, or a record \
                 that cannot be read); re-trigger the workflow for a fresh run"
            ),
        }
    }

    /// The values the interface's sentence names.
    pub fn params(&self) -> BTreeMap<String, String> {
        let mut params = BTreeMap::new();
        match self {
            Self::Child { parent_run_id } => {
                params.insert("parent_run_id".into(), parent_run_id.clone());
            }
            Self::WorktreeGone { path, branches } => {
                params.insert("path".into(), path.clone());
                if !branches.is_empty() {
                    params.insert("branches".into(), branches.join(", "));
                }
            }
            Self::LimitReached { reason } => {
                let counts = reason
                    .split_once('(')
                    .and_then(|(_, rest)| rest.split_once(')'))
                    .and_then(|(counts, _)| counts.split_once('/'));
                if let Some((running, max)) = counts {
                    params.insert("running".into(), running.into());
                    params.insert("max".into(), max.into());
                }
            }
            Self::UncertainEffect { step, step_type } => {
                params.insert("step".into(), step.clone());
                params.insert("step_type".into(), step_type.clone());
            }
            Self::UnknownReplay { step } => {
                params.insert("step".into(), step.clone());
            }
            _ => {}
        }
        params
    }
}

/// The refusal of a run whose recorded worktree is gone.
pub(crate) fn worktree_gone(run: &WorkflowRun) -> Option<FailedResumeRefusal> {
    let path = run.workspace_path.as_deref()?;
    if std::path::Path::new(path).exists() {
        return None;
    }
    Some(FailedResumeRefusal::WorktreeGone {
        path: path.to_string(),
        branches: run
            .produced_branches
            .iter()
            .map(|branch| branch.branch_name.clone())
            .collect(),
    })
}

/// The step a Failed run stopped on when it is a step of its own that failed:
/// its last result, Failed, no rollback, naming a step of `workflow`.
fn failed_step<'a>(workflow: &'a Workflow, run: &WorkflowRun) -> Option<(usize, &'a WorkflowStep)> {
    let last = run.step_results.last()?;
    if last.status != RunStatus::Failed || last.is_rollback {
        return None;
    }
    workflow
        .steps
        .iter()
        .enumerate()
        .find(|(_, step)| step.name == last.step_name)
}

/// Why `run` may not resume from its failed step, judged on the run and its
/// pinned `workflow` alone (without it, what needs the steps is not judged);
/// `None` when it may.
pub fn refusal(workflow: Option<&Workflow>, run: &WorkflowRun) -> Option<FailedResumeRefusal> {
    if run.run_type == "subworkflow" || run.parent_run_id.is_some() {
        return Some(FailedResumeRefusal::Child {
            parent_run_id: run.parent_run_id.clone().unwrap_or_default(),
        });
    }
    if run.run_type == "batch" {
        return Some(FailedResumeRefusal::Batch);
    }
    if let Some(reason) = super::safety::run_terminal_stop(run) {
        return Some(FailedResumeRefusal::TerminalStop { reason });
    }
    if matches!(run.status, RunStatus::Cancelled | RunStatus::StoppedByGuard) {
        return Some(FailedResumeRefusal::TerminalStop {
            reason: format!("the run is {:?}", run.status),
        });
    }
    if run.step_results.iter().any(|result| result.is_rollback) {
        return Some(FailedResumeRefusal::Compensated);
    }
    let workflow = workflow?;
    // Two steps share the failed step's name: which one failed, and which one a
    // resume would run again, cannot be told.
    if let Some(last) = run.step_results.last() {
        let shared = workflow
            .steps
            .iter()
            .filter(|step| step.name == last.step_name)
            .count()
            > 1;
        if shared && last.status == RunStatus::Failed && !last.is_rollback {
            return Some(FailedResumeRefusal::UnknownReplay {
                step: last.step_name.clone(),
            });
        }
    }
    match failed_step(workflow, run) {
        Some((_, step)) if matches!(step.step_type, StepType::Gate) => {
            Some(FailedResumeRefusal::OwnerStop)
        }
        Some(_) => None,
        None => Some(FailedResumeRefusal::NotResumable),
    }
}

/// At the end of a run, before its terminal write: a Failed top-level run that
/// stopped on one of its own steps is marked resumable from it, and its failed
/// step's possible external effect is recorded as the Interrupted resume reads
/// it, a SubWorkflow step named in `sub_workflow_effects` included. Returns
/// whether it is resumable: what it keeps is not cleaned up then.
pub fn mark(
    workflow: &Workflow,
    run: &mut WorkflowRun,
    inherited_workspace: bool,
    sub_workflow_effects: &std::collections::HashSet<usize>,
) -> bool {
    run.state.remove(RESUMABLE_FAILURE_STATE_KEY);
    if run.status != RunStatus::Failed
        || inherited_workspace
        || refusal(Some(workflow), run).is_some()
    {
        return false;
    }
    let Some((index, step)) = failed_step(workflow, run) else {
        return false;
    };
    let marker = ResumableFailure {
        version: 1,
        step_name: step.name.clone(),
        step_type: format!("{:?}", step.step_type),
        failed_at: Utc::now(),
        occurrence: uuid::Uuid::new_v4().to_string(),
    };
    let Ok(json) = serde_json::to_string(&marker) else {
        return false;
    };
    let step = step.clone();
    let reaches_effect = sub_workflow_effects.contains(&index);
    if super::runner::record_failed_step_intent(run, &step, index, reaches_effect).is_err() {
        return false;
    }
    run.state
        .insert(RESUMABLE_FAILURE_STATE_KEY.to_string(), json);
    true
}

/// The mark of a resumable failure, as `run` holds it.
pub fn failure(run: &WorkflowRun) -> Option<ResumableFailure> {
    run.state
        .get(RESUMABLE_FAILURE_STATE_KEY)
        .and_then(|raw| serde_json::from_str(raw).ok())
}

/// Whether the failure `marker` records is past `ttl_days` at `now` (`0` keeps
/// it): the same deadline the boot expiry applies, checked at request time.
pub fn expired(marker: &ResumableFailure, ttl_days: u32, now: DateTime<Utc>) -> bool {
    ttl_days > 0 && now - marker.failed_at >= chrono::Duration::days(i64::from(ttl_days))
}

/// Whether `run` is a Failed run still resumable from its failed step.
pub fn is_resumable(run: &WorkflowRun) -> bool {
    run.status == RunStatus::Failed && run.state.contains_key(RESUMABLE_FAILURE_STATE_KEY)
}

/// KT-2088 — at boot: resumable Failed runs that finished more than `ttl_days`
/// ago give up what they kept for the resume (the mark, the pinned definition,
/// the value snapshots, the artifacts); the terminal-run purge that follows
/// takes their worktree. `0` keeps them. Returns how many were released.
pub async fn expire(db: &crate::db::Database, ttl_days: u32, now: DateTime<Utc>) -> usize {
    if ttl_days == 0 {
        return 0;
    }
    let cutoff = now - chrono::Duration::days(i64::from(ttl_days));
    let released = db
        .with_conn(move |conn| {
            let ids = crate::db::workflows::resumable_failures_finished_before(conn, cutoff)?;
            let mut released = Vec::new();
            for id in ids {
                let keys = [
                    RESUMABLE_FAILURE_STATE_KEY,
                    super::runner::UNCERTAIN_SIDE_EFFECT_STATE_KEY,
                ];
                if !crate::db::workflows::remove_failed_run_state_keys(conn, &id, &keys)? {
                    continue;
                }
                super::run_pins::purge(conn, &id)?;
                crate::db::execution_variable_snapshots::purge_run_lifetime_snapshot(
                    conn, "workflow", &id, now,
                )?;
                released.push(id);
            }
            Ok(released)
        })
        .await;
    match released {
        Ok(ids) => {
            for id in &ids {
                super::run_artifacts::remove(id);
            }
            ids.len()
        }
        Err(error) => {
            tracing::warn!("resumable failed runs not expired: {error}");
            0
        }
    }
}
