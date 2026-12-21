//! Executor for `StepType::SubWorkflow` — runs another workflow as a nested
//! child run (recursive sub-workflows, spec `docs/design/recursive-subworkflows.md`).
//!
//! **Phase 1b-i (this file): the re-entrant executor.** Loads the target
//! workflow, creates a child `WorkflowRun` (`parent_run_id` set, `run_type =
//! "subworkflow"`), then re-enters `runner::execute_run` on it via `Box::pin`
//! (async self-recursion needs boxing). The child runs with its OWN steps,
//! Goto/loops and gates-conditions — so "tests fail → back to implement, N×
//! max" lives entirely inside the child. The child's terminal status maps to
//! this step (Success → `OK`, else `SUBWF_FAILED`, branchable via the
//! parent's `on_result`); its tokens aggregate onto the step; its run id is
//! recorded on `StepResult.child_run_id` for drill-down.
//!
//! Recursion is bounded by `MAX_SUBWORKFLOW_DEPTH` (runtime guard here +
//! static guard at save). Cycles are blocked at save (the graph validator);
//! the depth cap is the runtime backstop against runaway nesting.
//!
//! **Known Phase-1b-i limitations** (hardened later, documented honestly):
//! - **Budget is per-child, not shared** — each level has its own
//!   `max_llm_calls`/timeout; total is bounded by depth × per-workflow cap.
//!   The `SharedBudget` refactor (spec §4.2) is Phase 1b-ii.
//! - **Cancel does not cascade** — cancelling the parent doesn't auto-cancel
//!   an in-flight child; the child has its own `/cancel`. Cascade is a follow-up.
//! - **Worktree is per-child** (named by run_id → no collision); sharing/merge
//!   is Phase 2.

use std::time::Instant;

use chrono::Utc;
use serde_json::json;
use uuid::Uuid;

use crate::models::setup::{AgentsConfig, TokensConfig};
use crate::models::{
    PromptVariable, PromptVariableSource, RunStatus, StepResult, Workflow, WorkflowRun,
    WorkflowStep,
};

use super::steps::StepOutcome;
use super::template::TemplateContext;

/// Max nesting depth — mirrors `api::workflows::MAX_SUBWORKFLOW_DEPTH` (the
/// save-time static cap). Kept as a local const to avoid an api→workflows dep.
const MAX_SUBWORKFLOW_DEPTH: usize = 5;

/// What a parent run hands a child launch: the context its variable templates
/// render in, the parent's declarations and its project.
#[derive(Clone, Copy)]
pub struct ChildLaunch<'a> {
    pub ctx: &'a TemplateContext,
    pub parent_variables: &'a [PromptVariable],
    pub parent_project_id: Option<&'a str>,
    /// The parent runner's own cancellation token. The registry entry is
    /// removed before the token is cancelled, so it cannot be looked up.
    pub cancel: Option<&'a tokio_util::sync::CancellationToken>,
}

/// A mapping may not read a parent variable resolved from the project
/// environment or the Kronn context: secrets are never forwarded, the child
/// declares its own. Pure, shared by save-time validation and the executors.
pub fn secret_mapping_error(
    step: &WorkflowStep,
    parent_variables: &[PromptVariable],
) -> Option<String> {
    let mut mappings: Vec<_> = step.sub_workflow_variables.iter().collect();
    mappings.sort();
    for (name, template) in mappings {
        if name.trim().is_empty() {
            return Some(format!(
                "Step « {} » : a `sub_workflow_variables` entry has an empty variable name.",
                step.name
            ));
        }
        let paths = match super::template::placeholder_paths(template) {
            Ok(paths) => paths,
            Err(error) => {
                let step_name = &step.name;
                return Some(format!(
                    "Step « {step_name} » : `sub_workflow_variables.{name}` is not a valid template: {error}"
                ));
            }
        };
        for path in paths {
            let secret = parent_variables.iter().any(|variable| {
                variable.name == path
                    && variable.source.clone().unwrap_or_default()
                        != PromptVariableSource::UserInput
            });
            if secret {
                return Some(format!(
                    "Step « {} » : `sub_workflow_variables.{name}` reads `{path}`, a variable resolved from the project environment or the Kronn context. Secrets are not forwarded; declare the variable on the child workflow with its own source.",
                    step.name
                ));
            }
        }
    }
    None
}

/// The project a child runs in: the parent run's when the child serves it
/// (a multi-project child, KT-851), else its own when pinned, else the
/// parent run's.
pub fn child_project_id(child: &Workflow, parent_project_id: Option<&str>) -> Option<String> {
    if let (Some(scope), Some(parent)) = (child.project_scope.as_ref(), parent_project_id) {
        if scope.allows(child.project_id.as_deref(), parent) {
            return Some(parent.to_string());
        }
    }
    child
        .project_id
        .clone()
        .or_else(|| parent_project_id.map(str::to_string))
}

/// A child running for another project must not attach to the parent's
/// worktree: that checkout belongs to another repository.
pub fn pinned_to_another_project(child: &Workflow, parent_project_id: Option<&str>) -> bool {
    child_project_id(child, parent_project_id).as_deref() != parent_project_id
}

/// Whether `step` runs its sub-workflow once per item of a file, as the run reads it.
pub fn is_foreach(step: &WorkflowStep) -> bool {
    step.sub_workflow_foreach_file
        .as_deref()
        .is_some_and(|file| !file.trim().is_empty())
}

/// KT-2223 — why a foreach refuses a child pinned to another project; the
/// readiness check gives the same reason before a run.
pub fn foreach_pinned_refusal(child_name: &str) -> String {
    format!(
        "Sub-workflow « {child_name} » is pinned to another project: a foreach child shares \
         the parent's worktree, so it must run in the parent's project."
    )
}

/// Every mapped name must be a launch variable of the child.
pub fn undeclared_mapping_error(step: &WorkflowStep, child: &Workflow) -> Option<String> {
    let mut names: Vec<_> = step.sub_workflow_variables.keys().collect();
    names.sort();
    names
        .into_iter()
        .find(|name| {
            !child
                .variables
                .iter()
                .any(|variable| &variable.name == *name)
        })
        .map(|name| {
            format!(
                "Step « {} » : workflow « {} » declares no launch variable `{name}`.",
                step.name, child.name
            )
        })
}

/// Renders a step's `sub_workflow_variables` strictly in the parent run.
pub fn render_child_variables(
    step: &WorkflowStep,
    ctx: &TemplateContext,
) -> Result<std::collections::HashMap<String, String>, String> {
    step.sub_workflow_variables
        .iter()
        .map(|(name, template)| {
            ctx.render_strict(template)
                .map(|value| (name.clone(), value))
                .map_err(|error| {
                    format!(
                        "Step « {} » : `sub_workflow_variables.{name}` could not be rendered: {error}",
                        step.name
                    )
                })
        })
        .collect()
}

/// Prepares the child's encrypted variable snapshot exactly like a manual
/// launch. `None` when the child declares no variable (nothing to prepare).
/// What a child run carries from its variable preflight.
#[derive(Default)]
struct PreparedChild {
    snapshot: Option<(String, chrono::DateTime<Utc>)>,
    /// Rendered like a manual launch's, so admission counts the right bucket.
    concurrency_key: Option<String>,
}

async fn prepare_child_snapshot(
    state: &crate::AppState,
    child: &Workflow,
    child_run_id: &str,
    supplied: std::collections::HashMap<String, String>,
    parent_project_id: Option<&str>,
) -> Result<PreparedChild, String> {
    if child.variables.is_empty() {
        return Ok(PreparedChild::default());
    }
    let (secret, retention_days) = {
        let config = state.config.read().await;
        (
            config.encryption_secret.clone().ok_or_else(|| {
                "Variable preflight unavailable: encryption key missing".to_string()
            })?,
            config.server.execution_variable_retention_days,
        )
    };
    let declarations = child.variables.clone();
    let project_id = child_project_id(child, parent_project_id);
    let run_id = child_run_id.to_string();
    let prepared = state
        .db
        .with_conn(move |conn| {
            crate::core::execution_variables::prepare(
                conn,
                crate::core::execution_variables::PrepareRequest {
                    declarations: &declarations,
                    supplied: &supplied,
                    context: &std::collections::HashMap::new(),
                    project_id: project_id.as_deref(),
                    discussion_id: None,
                    environment_ref: "project_mcp_configs",
                    run_kind: "workflow",
                    run_id: &run_id,
                    encryption_secret: &secret,
                    retention_days,
                },
            )
        })
        .await
        .map_err(|error| format!("Variable preflight failed: {error}"))?
        .map_err(|failures| {
            format!(
                "preflight_failed:{}",
                serde_json::to_string(&failures).unwrap_or_default()
            )
        })?;
    let concurrency_key = match child.concurrency_key.as_deref() {
        Some(template) => crate::workflows::concurrency::render_key(
            template,
            &child.variables,
            &prepared.resolved.values,
        )?,
        None => None,
    };
    Ok(PreparedChild {
        snapshot: Some((prepared.snapshot_id, prepared.resolved.resolved_at)),
        concurrency_key,
    })
}

fn insert_snapshot_marker(
    trigger: &mut serde_json::Map<String, serde_json::Value>,
    snapshot: Option<(String, chrono::DateTime<Utc>)>,
) {
    if let Some((snapshot_id, resolved_at)) = snapshot {
        trigger.insert("execution_snapshot_id".into(), snapshot_id.into());
        trigger.insert(
            "variables_resolved_at".into(),
            resolved_at.to_rfc3339().into(),
        );
    }
}

/// Run a sub-workflow as a child run. `current_depth` is the depth of the
/// PARENT run (0 for a top-level run); the child is created at
/// `current_depth + 1`. `parent_run_id` links the child for drill-down.
///
/// KT-1755 — this function is on the recursion path (the child's own
/// SubWorkflow step comes back here), so it stays small: everything that runs
/// before and after the child lives in `prepare_child` and `finish_child`,
/// whose frames are gone by the time the child runs. In a debug build every
/// local of a big body keeps its own stack slot, so inlining them here would
/// charge each nesting level for the whole function.
#[allow(clippy::too_many_arguments)]
pub async fn execute_sub_workflow_step(
    state: &crate::AppState,
    parent_run_id: &str,
    current_depth: usize,
    step: &WorkflowStep,
    tokens_config: &TokensConfig,
    agents_config: &AgentsConfig,
    // Phase 1b-ii — the parent tree's shared LLM-calls budget, handed to the
    // child so the WHOLE nested orchestration shares one quota (no per-child
    // reset that would let a deep tree spend depth × cap).
    budget: super::runner::SharedBudget,
    // Phase 2 (worktree handoff) — the parent run's worktree path, when it has
    // one. The child SHARES it (attaches, commits to the parent's branch) so a
    // later parent step (`create_pr`) sees the child's work. `None` → the child
    // gets its own worktree (legacy Phase 1 behaviour, e.g. parent in main tree).
    parent_workspace: Option<String>,
    launch: ChildLaunch<'_>,
) -> StepOutcome {
    let start = Instant::now();
    let ChildToRun {
        child_wf,
        mut child_run,
        child_workspace,
    } = match Box::pin(prepare_child(
        state,
        parent_run_id,
        current_depth,
        step,
        tokens_config,
        agents_config,
        budget.clone(),
        parent_workspace,
        launch,
        start,
    ))
    .await
    {
        Ok(ready) => *ready,
        Err(outcome) => return outcome,
    };

    // Re-enter the runner on the child. `Box::pin` breaks the otherwise-
    // infinite async recursion type (execute_run → dispatch → here → execute_run).
    let exec_res = Box::pin(crate::workflows::runner::execute_run(
        state.clone(),
        &child_wf,
        &mut child_run,
        tokens_config,
        agents_config,
        None,            // no live SSE for the child in Phase 1; the tree endpoint reads DB
        Some(budget),    // SHARED budget — child counts against the tree-wide quota
        child_workspace, // Phase 2 — share the parent's worktree when present
    ))
    .await;
    if let Err(e) = exec_res {
        // execute_run returns Err only on infra failure; the child status may
        // still be set. Log and fall through to the status mapping.
        tracing::warn!(
            target: "kronn::sub_workflow",
            child_run = %child_run.id, "sub-workflow run errored: {}", e
        );
    }
    finish_child(step, start, &child_wf, &child_run)
}

/// What `prepare_child` hands the runner: the child workflow, its run row
/// (already inserted or claimed) and the worktree it shares, if any.
struct ChildToRun {
    child_wf: Workflow,
    child_run: WorkflowRun,
    child_workspace: Option<String>,
}

/// Everything a sub-workflow step does before its child runs. `Err` is the
/// step's final outcome: a refusal, or the whole foreach fan-out. It is
/// returned once per step, not built in a loop: boxing it would only add noise.
#[allow(clippy::too_many_arguments, clippy::result_large_err)]
async fn prepare_child(
    state: &crate::AppState,
    parent_run_id: &str,
    current_depth: usize,
    step: &WorkflowStep,
    tokens_config: &TokensConfig,
    agents_config: &AgentsConfig,
    budget: super::runner::SharedBudget,
    parent_workspace: Option<String>,
    launch: ChildLaunch<'_>,
    start: Instant,
) -> Result<Box<ChildToRun>, StepOutcome> {
    if let Some(error) = secret_mapping_error(step, launch.parent_variables) {
        return Err(fail(step, start, error));
    }

    let target = match step
        .sub_workflow_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        Some(t) => t.to_string(),
        None => {
            return Err(fail(
                step,
                start,
                "SubWorkflow step missing `sub_workflow_id`.".into(),
            ))
        }
    };

    // Runtime depth backstop (save-validation caps statically; this guards a
    // hand-edited JSON or a workflow edited after a reference was created).
    let child_depth = current_depth.saturating_add(1);
    if child_depth_exceeds(current_depth) {
        return Err(fail(step, start, format!(
            "Sub-workflow depth limit ({MAX_SUBWORKFLOW_DEPTH}) exceeded at `{target}` — refusing to recurse further."
        )));
    }

    // 2026-06-12 Phase 3b (MVP) — per-item fan-out. When the step declares
    // `sub_workflow_foreach_file`, the child workflow runs ONCE PER ITEM of
    // that JSON-array file (written by an upstream step like triage), each
    // item exposed to the child via `.kronn/current_task.json` in the SHARED
    // worktree. Sequential by design: no worktree race, no merge machinery —
    // the token gain comes from per-item scoped context, not parallelism.
    if let Some(ff) = step
        .sub_workflow_foreach_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Err(execute_foreach(
            state,
            parent_run_id,
            child_depth,
            step,
            tokens_config,
            agents_config,
            budget,
            parent_workspace,
            &target,
            ff,
            start,
            launch,
        )
        .await);
    }

    // Load the child workflow definition.
    let target_for_db = target.to_string();
    let pinned_parent = parent_run_id.to_string();
    // The parent's pinned revision of the child (KT-1096).
    let child_wf = match state
        .db
        .with_conn(move |c| {
            crate::workflows::run_pins::sub_workflow_for(c, &pinned_parent, &target_for_db)
        })
        .await
    {
        // A child disabled when its parent pinned it, or switched off by a
        // human since, is not run under the parent's activation (KT-1037).
        Ok(Ok(Some(w))) if !w.enabled => {
            return Err(fail(
                step,
                start,
                format!(
                    "Sub-workflow `{}` ({target}) is disabled: a human must review and enable it \
                     before its parent can run it.",
                    w.name
                ),
            ))
        }
        Ok(Err(reason)) => return Err(fail(step, start, reason)),
        Ok(Ok(Some(w))) => w,
        Ok(Ok(None)) => {
            return Err(fail(
                step,
                start,
                format!("Sub-workflow `{target}` not found (deleted? wrong id?)."),
            ))
        }
        Err(e) => {
            return Err(fail(
                step,
                start,
                format!("DB error loading sub-workflow `{target}`: {e}"),
            ))
        }
    };

    if let Some(error) = undeclared_mapping_error(step, &child_wf) {
        return Err(fail(step, start, error));
    }
    let supplied = match render_child_variables(step, launch.ctx) {
        Ok(values) => values,
        Err(error) => return Err(fail(step, start, error)),
    };

    // The child this step left waiting for its provider quota, if the parent
    // is resuming it (KT-1119): reclaimed at its step instead of rerun whole.
    let parent_run = {
        let pid = parent_run_id.to_string();
        state
            .db
            .with_conn(move |c| crate::db::workflows::get_run(c, &pid))
            .await
            .ok()
            .flatten()
    };
    let parent_resumes_quota = parent_run.as_ref().is_some_and(super::quota_wait::can_wait);
    let recorded_child = match parent_run
        .as_ref()
        .and_then(|run| super::quota_wait::mirrored_child(&run.state, &step.name))
    {
        Some((mirrored_id, mirrored_wait)) => {
            let found = state
                .db
                .with_conn(move |c| crate::db::workflows::get_run(c, &mirrored_id))
                .await
                .ok()
                .flatten();
            // The child this parent mirrored, whichever wait it is parked on
            // now: a child woken and refused again waits under a new identity,
            // and the claim below compares-and-sets on that current one.
            found
                .filter(|child| {
                    child.parent_run_id.as_deref() == Some(parent_run_id)
                        && child.workflow_id == child_wf.id
                })
                .inspect(|child| {
                    let current = super::quota_wait::pending_wait(child).map(|wait| &wait.id);
                    if current.is_some_and(|id| *id != mirrored_wait) {
                        tracing::info!(
                            target: "kronn::sub_workflow",
                            parent_run = %parent_run_id, child_run = %child.id,
                            "sub-workflow child re-parked under a newer wait — following it"
                        );
                    }
                })
        }
        None => None,
    };
    // A child that is no longer waiting is not replaced by a fresh one: that
    // would redo its steps, or run what a human cancelled.
    if let Some(child) = recorded_child.as_ref().filter(|child| {
        !matches!(
            child.status,
            RunStatus::WaitingQuota | RunStatus::Interrupted
        )
    }) {
        return Err(fail(
            step,
            start,
            ended_while_waiting(&child_wf.name, &child.status),
        ));
    }
    let waiting_child = recorded_child;

    // Build + persist the child run. The depth marker rides in
    // `trigger_context` so the child's OWN SubWorkflow steps read the right
    // depth (the dispatch reads `__subwf_depth__`).
    let now = Utc::now();
    let child_run_id = waiting_child
        .as_ref()
        .map_or_else(|| Uuid::new_v4().to_string(), |child| child.id.clone());
    // A child resumed after its wait keeps the context it was created with
    // (pinned variables, markers it accumulated); only what this pass owns is
    // set again.
    let mut trigger = waiting_child
        .as_ref()
        .and_then(|child| child.trigger_context.as_ref())
        .and_then(serde_json::Value::as_object)
        .cloned()
        .unwrap_or_default();
    trigger.insert("__subwf_depth__".into(), json!(child_depth));
    if parent_resumes_quota {
        trigger.insert(super::quota_wait::PARENT_RESUMES_KEY.into(), json!(true));
    }
    if let Some(variant) = super::shadow::parent_variant(state, parent_run_id).await {
        trigger.insert(super::shadow::VARIANT_KEY.into(), json!(variant));
    }
    // Its variables were resolved when it started: a resume neither resolves
    // them again nor moves the child to another concurrency bucket.
    let pinned_concurrency_key = waiting_child.as_ref().and_then(|child| {
        let pinned = trigger.contains_key("execution_snapshot_id")
            && (child.concurrency_key.is_some() || child_wf.concurrency_key.is_none());
        pinned.then(|| child.concurrency_key.clone())
    });
    let concurrency_key = match pinned_concurrency_key {
        Some(key) => key,
        None => {
            let prepared = match prepare_child_snapshot(
                state,
                &child_wf,
                &child_run_id,
                supplied,
                launch.parent_project_id,
            )
            .await
            {
                Ok(prepared) => prepared,
                Err(error) => return Err(fail(step, start, error)),
            };
            insert_snapshot_marker(&mut trigger, prepared.snapshot);
            prepared.concurrency_key
        }
    };
    let fresh = WorkflowRun {
        outcome: None,
        id: child_run_id.clone(),
        workflow_id: child_wf.id.clone(),
        status: RunStatus::Pending,
        trigger_context: Some(serde_json::Value::Object(trigger)),
        step_results: vec![],
        tokens_used: 0,
        shadow_tokens_used: 0,
        // Phase 1b-i: child gets its OWN workspace (execute_run handles it,
        // named by run_id → no collision). Sharing/merge is Phase 2.
        workspace_path: None,
        started_at: now,
        finished_at: None,
        run_type: "subworkflow".into(),
        batch_total: 0,
        batch_completed: 0,
        batch_failed: 0,
        batch_no_response: 0,
        batch_name: None,
        parent_run_id: Some(parent_run_id.to_string()),
        state: Default::default(),
        produced_branches: vec![],
        concurrency_key: concurrency_key.clone(),
        triggered_by_run_id: None,
        project_id: child_project_id(&child_wf, launch.parent_project_id),
        parent_workflow_id: None,
        parent_workflow_name: None,
        parent_run_started_at: None,
    };
    let child_workspace = if pinned_to_another_project(&child_wf, launch.parent_project_id) {
        None
    } else {
        parent_workspace
    };
    let enforced_deadline = budget.deadline().map(|(deadline, _)| deadline);
    let child_run = if let Some(mut child) = waiting_child {
        // The child keeps its steps and its active-time clock; only its
        // trigger context and concurrency key are rendered again, like a
        // foreach item's resume.
        child.trigger_context = fresh.trigger_context;
        child.concurrency_key = concurrency_key;
        let claim = std::sync::Arc::new(tokio::sync::Mutex::new(child));
        let claimed = wait_for_capacity(launch.cancel, capacity_deadline(&budget), || {
            let claim = claim.clone();
            async move {
                let mut child = claim.lock().await;
                super::runner::try_claim_interrupted_run_row(state, &mut child, enforced_deadline)
                    .await
            }
        })
        .await;
        let child = claim.lock().await.clone();
        match claimed {
            Ok(Ok(())) => child,
            Ok(Err(reason)) => {
                return Err(fail(
                    step,
                    start,
                    format!(
                        "Sub-workflow « {} » could not resume after its quota wait: {reason}",
                        child_wf.name
                    ),
                ))
            }
            Err(e) => {
                // Cancelled between the read and the claim: say so, rather
                // than report a lost claim.
                let id = child.id.clone();
                let current = state
                    .db
                    .with_conn(move |c| crate::db::workflows::get_run(c, &id))
                    .await
                    .ok()
                    .flatten();
                let message = match current.filter(|run| run.status == RunStatus::Cancelled) {
                    Some(run) => ended_while_waiting(&child_wf.name, &run.status),
                    None => format!(
                        "Sub-workflow « {} » could not be claimed after its quota wait: {e}",
                        child_wf.name
                    ),
                };
                return Err(fail(step, start, message));
            }
        }
    } else {
        // Same admission as a manual launch or TriggerWorkflow: a child over its
        // workflow's concurrency_limit fails the step instead of running twice.
        let to_insert = fresh.clone();
        let admission = child_wf.clone();
        match state
            .db
            .with_conn(move |c| {
                crate::workflows::concurrency::insert_child_within_limit(
                    c,
                    &admission,
                    &to_insert,
                    enforced_deadline,
                )
            })
            .await
        {
            Ok(Ok(())) => fresh,
            Ok(Err(reason)) => {
                return Err(fail(
                    step,
                    start,
                    format!("Sub-workflow « {} » not started: {reason}", child_wf.name),
                ))
            }
            Err(e) => {
                return Err(fail(
                    step,
                    start,
                    format!("Failed to create sub-workflow run row: {e}"),
                ))
            }
        }
    };

    tracing::info!(
        target: "kronn::sub_workflow",
        parent_run = %parent_run_id, child_run = %child_run.id,
        sub_workflow = %child_wf.id, depth = child_depth,
        "entering sub-workflow"
    );

    Ok(Box::new(ChildToRun {
        child_wf,
        child_run,
        child_workspace,
    }))
}

/// Map the child's terminal status onto its parent step.
fn finish_child(
    step: &WorkflowStep,
    start: Instant,
    child_wf: &Workflow,
    child_run: &WorkflowRun,
) -> StepOutcome {
    let child_status = child_run.status.clone();
    let success = matches!(child_status, RunStatus::Success);
    // Neither a success nor a failure yet: the parent waits with it (KT-1119).
    let quota_wait = super::quota_wait::pending_wait(child_run).cloned();
    let status_str = if success {
        "OK"
    } else if quota_wait.is_some() {
        "SUBWF_WAITING_QUOTA"
    } else {
        "SUBWF_FAILED"
    };
    let signal = status_str;
    let child_tokens = measured_run_tokens(child_run);
    let summary = format!(
        "Sous-workflow « {} » → {:?} ({} étapes, {}){}",
        child_wf.name,
        child_status,
        child_run.step_results.len(),
        tokens_label(child_tokens),
        if quota_wait.is_some() {
            ", en attente de quota fournisseur"
        } else {
            ""
        },
    );
    // 2026-06-11 Phase 2 (§5 envelope enrichment) — expose the child's LAST
    // step output + name so a parent step (`create_pr`, `ready_gate`) can read
    // the child's verdict via `{{steps.<subwf>.data.last_output}}` instead of
    // reaching for child-internal step names (which don't resolve across the
    // parent/child boundary). `last_output` carries the review verdict, test
    // signals, etc. — whatever the child's terminal step printed.
    let last = child_run.step_results.last();
    let data = json!({
        "child_run_id": child_run.id,
        "child_workflow_id": child_wf.id,
        "child_status": format!("{child_status:?}"),
        "child_steps": child_run.step_results.len(),
        "waiting_quota": quota_wait.is_some(),
        "last_step": last.map(|s| s.step_name.clone()),
        "last_output": last.map(|s| s.answer().to_string()),
    });
    let output =
        super::step_output_format::format_step_output(data, status_str, &summary, None, &[signal]);
    // A waiting step has no verdict for `on_result` to branch on yet.
    let condition_action = if quota_wait.is_some() {
        None
    } else {
        super::steps::evaluate_conditions(&step.on_result, &output)
    };
    let condition_result = condition_action.as_ref().map(|a| match a {
        crate::models::ConditionAction::Stop => "Stop".to_string(),
        crate::models::ConditionAction::Skip => "Skip".to_string(),
        crate::models::ConditionAction::Goto { step_name, .. } => format!("Goto:{step_name}"),
    });

    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            // child Failed/StoppedByGuard/Cancelled → step Failed (parent's
            // on_result can branch on SUBWF_FAILED to retry/escalate). A waiting
            // child reads as Failed here; the runner turns it into the
            // parent's own wait.
            status: if success {
                RunStatus::Success
            } else {
                RunStatus::Failed
            },
            output,
            tokens_used: child_tokens, // aggregate child cost onto the step
            duration_ms: start.elapsed().as_millis() as u64,
            started_at: None,
            condition_result,
            envelope_detected: Some(true),
            step_kind: None,
            step_agent: None,
            step_model: None,
            step_api_plugin_slug: None,
            step_api_endpoint_path: None,
            is_rollback: false,
            child_run_id: Some(child_run.id.clone()),
            agent_provenance: None,
            native_tool_calls: Box::default(),
            cached_prompt_tokens: None,
            cache_write_prompt_tokens: None,
            last_activity: None,
            quota_wait,
            terminal_stop: crate::workflows::safety::run_terminal_stop(child_run),
            output_bytes: None,
            output_truncated: None,
            output_preview: None,
        },
        condition_action,
    }
}

/// Why a step does not resume the child it left waiting for its quota (KT-1119).
fn ended_while_waiting(child_name: &str, status: &RunStatus) -> String {
    match status {
        RunStatus::Cancelled => format!(
            "Sub-workflow « {child_name} » was cancelled while its parent waited for the provider quota — it is not restarted."
        ),
        other => format!(
            "Sub-workflow « {child_name} » is {other:?}, no longer waiting for the provider quota — it is not restarted."
        ),
    }
}

/// KT-2088 — the most workflows one walk reads before it gives up.
const MAX_REACHED_WORKFLOWS: usize = 256;

/// KT-2088 — why replaying the SubWorkflow `step` of `run_id` may replay an
/// external effect: a step of a workflow it reaches, at any depth, through the
/// definitions the run loads (`run_pins::sub_workflow_for`, as its execution
/// does), `on_failure` included. A run with no pinned definitions (live ones
/// may change under it), a workflow that cannot be loaded or a walk past
/// [`MAX_REACHED_WORKFLOWS`] counts as one: only a complete walk of pinned
/// definitions proves there is none. `None` for any other step.
pub fn reachable_effect(
    conn: &rusqlite::Connection,
    run_id: &str,
    step: &WorkflowStep,
) -> anyhow::Result<Option<String>> {
    if step.step_type != crate::models::StepType::SubWorkflow {
        return Ok(None);
    }
    let target = |step: &WorkflowStep| {
        step.sub_workflow_id
            .as_deref()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(String::from)
    };
    let Some(first) = target(step) else {
        return Ok(Some(format!("step `{}` names no sub-workflow", step.name)));
    };
    if !crate::db::workflow_run_pins::has_pin(conn, run_id)? {
        return Ok(Some("the run has no pinned definitions".into()));
    }
    let mut visited = std::collections::HashSet::new();
    let mut pending = vec![first];
    while let Some(id) = pending.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        if visited.len() > MAX_REACHED_WORKFLOWS {
            return Ok(Some(format!(
                "sub-workflow walk limit exceeded ({MAX_REACHED_WORKFLOWS} workflows)"
            )));
        }
        let workflow = match crate::workflows::run_pins::sub_workflow_for(conn, run_id, &id)? {
            Ok(Some(workflow)) => workflow,
            Ok(None) => return Ok(Some(format!("sub-workflow `{id}` not found"))),
            Err(reason) => return Ok(Some(reason)),
        };
        for reached in workflow.steps.iter().chain(workflow.on_failure.iter()) {
            if let Some(step_type) = super::runner::uncertain_side_effect_type(&reached.step_type) {
                return Ok(Some(format!(
                    "`{}` › `{}` ({step_type})",
                    workflow.name, reached.name
                )));
            }
            if reached.external_effect {
                return Ok(Some(format!(
                    "`{}` › `{}` (external_effect)",
                    workflow.name, reached.name
                )));
            }
            if reached.step_type == crate::models::StepType::SubWorkflow {
                match target(reached) {
                    Some(next) => pending.push(next),
                    None => {
                        return Ok(Some(format!(
                            "`{}` › `{}` names no sub-workflow",
                            workflow.name, reached.name
                        )))
                    }
                }
            }
        }
    }
    Ok(None)
}

/// KT-2339 — what a foreach step fails with when its run has no git worktree.
pub const FOREACH_NEEDS_WORKTREE: &str =
    "SubWorkflow foreach requires the parent to run in a git worktree (the items file lives there).";

/// KT-2339 — why a run of its own gets no git worktree for a foreach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingWorktree {
    /// The workflow asks for none (`workspace_config`).
    NotRequested,
    /// The run has no project to make one from.
    NoProject,
}

/// KT-2339 — the first SubWorkflow foreach step of `wf` when a run of its own
/// gets no git worktree, and why: that step can only fail. Read on the stored
/// definition, where a project scope stands for the project each run resolves.
pub fn foreach_without_worktree(wf: &Workflow) -> Option<(&WorkflowStep, MissingWorktree)> {
    foreach_without_worktree_in(wf, wf.project_id.is_some() || wf.project_scope.is_some())
}

/// [`foreach_without_worktree`] for a run whose project is already resolved.
pub fn foreach_without_worktree_in(
    wf: &Workflow,
    has_project: bool,
) -> Option<(&WorkflowStep, MissingWorktree)> {
    let missing = if !has_project {
        MissingWorktree::NoProject
    } else if !super::runner::workflow_requests_workspace(wf.workspace_config.as_ref()) {
        MissingWorktree::NotRequested
    } else {
        return None;
    };
    let step = wf.steps.iter().chain(wf.on_failure.iter()).find(|step| {
        step.step_type == crate::models::StepType::SubWorkflow
            && step
                .sub_workflow_foreach_file
                .as_deref()
                .is_some_and(|file| !file.trim().is_empty())
    })?;
    Some((step, missing))
}

/// KT-2339 — whether the schedule, the save and readiness check a foreach's
/// worktree: a Manual workflow runs as a sub-workflow, in its caller's
/// worktree, or is launched, and a launch is refused on its own.
pub fn foreach_check_applies(wf: &Workflow) -> bool {
    !matches!(wf.trigger, crate::models::WorkflowTrigger::Manual)
}

/// KT-2339 — the first step of `wf`, rollback chain included as readiness
/// reads it, whose sub-workflow, or one that sub-workflow runs in turn, is
/// disabled, with that workflow: the run stops there. `lookup` reads a
/// workflow by id.
pub fn disabled_sub_workflow<'a>(
    wf: &'a Workflow,
    lookup: &dyn Fn(&str) -> Option<Workflow>,
) -> Option<(&'a WorkflowStep, Workflow)> {
    let mut path = vec![wf.id.clone()];
    wf.steps
        .iter()
        .chain(wf.on_failure.iter())
        .find_map(|step| Some((step, disabled_below(step, lookup, &mut path)?)))
}

fn disabled_below(
    step: &WorkflowStep,
    lookup: &dyn Fn(&str) -> Option<Workflow>,
    path: &mut Vec<String>,
) -> Option<Workflow> {
    if step.step_type != crate::models::StepType::SubWorkflow {
        return None;
    }
    let target = step
        .sub_workflow_id
        .as_deref()
        .map(str::trim)
        .filter(|target| !target.is_empty())?;
    // A cycle or a chain too deep is refused on its own, before any child runs.
    if path.iter().any(|id| id == target)
        || path.len() > crate::api::workflows::MAX_SUBWORKFLOW_DEPTH
    {
        return None;
    }
    let child = lookup(target)?;
    if !child.enabled {
        return Some(child);
    }
    path.push(child.id.clone());
    let found = child
        .steps
        .iter()
        .chain(child.on_failure.iter())
        .find_map(|step| disabled_below(step, lookup, path));
    path.pop();
    found
}

/// Phase 3b — cap on per-item fan-out (runaway-manifest backstop).
const MAX_FOREACH_ITEMS: usize = 30;

/// Save-time shape of `sub_workflow_foreach_file`: a plain path relative to
/// the worktree. Blank means no fan-out.
pub fn validate_foreach_file(path: &str) -> Result<(), String> {
    let path = path.trim();
    if path.is_empty() {
        return Ok(());
    }
    if path.contains('\\') || path.contains('\0') {
        return Err(format!(
            "`sub_workflow_foreach_file` `{path}`: use a plain worktree-relative path with `/` separators"
        ));
    }
    crate::core::repository_resources::validate_relative(path).map_err(|_| {
        format!(
            "`sub_workflow_foreach_file` `{path}` must be relative to the worktree, without `..`"
        )
    })
}

/// How often a foreach item re-checks its child workflow's capacity.
fn capacity_poll() -> std::time::Duration {
    if crate::core::test_mode::on() {
        std::time::Duration::from_millis(50)
    } else {
        std::time::Duration::from_secs(2)
    }
}

/// Time kept between the end of a capacity wait and the runner's timeout, so
/// the foreach can still record its skipped items before the runner drops it.
fn capacity_margin(timeout_seconds: u64) -> chrono::Duration {
    let tenth = std::time::Duration::from_secs(timeout_seconds) / 10;
    let margin = tenth.clamp(capacity_poll() * 2, std::time::Duration::from_secs(60));
    chrono::Duration::from_std(margin).unwrap_or_else(|_| chrono::Duration::seconds(60))
}

/// Until when a foreach item may wait for capacity: a margin before the
/// earliest deadline the runners above it enforce, as captured when each run
/// started. A budget without one (a caller outside a runner) gives no wait.
fn capacity_deadline(budget: &super::runner::SharedBudget) -> chrono::DateTime<Utc> {
    match budget.deadline() {
        Some((deadline, timeout_seconds)) => deadline - capacity_margin(timeout_seconds),
        None => Utc::now(),
    }
}

fn parent_cancelled(cancel: Option<&tokio_util::sync::CancellationToken>) -> bool {
    cancel.is_some_and(tokio_util::sync::CancellationToken::is_cancelled)
}

/// Retries `attempt` while the child workflow's concurrency limit refuses it,
/// until `deadline` or a parent cancel. A restart meanwhile interrupts the
/// parent, and its resume retries the item: nothing was inserted yet.
async fn wait_for_capacity<F, Fut>(
    cancel: Option<&tokio_util::sync::CancellationToken>,
    deadline: chrono::DateTime<Utc>,
    mut attempt: F,
) -> anyhow::Result<Result<(), String>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<Result<(), String>>>,
{
    let started = Instant::now();
    loop {
        match attempt().await? {
            Ok(()) => return Ok(Ok(())),
            Err(reason) => {
                if Utc::now() >= deadline || parent_cancelled(cancel) {
                    return Ok(Err(format!(
                        "{reason} Waited {} s for capacity, until the run's timeout or cancel.",
                        started.elapsed().as_secs()
                    )));
                }
                let left = (deadline - Utc::now()).to_std().unwrap_or_default();
                tokio::time::sleep(capacity_poll().min(left)).await;
            }
        }
    }
}

/// Run-time read: the saved shape again (a workflow stored before the check,
/// or edited by hand), then a worktree-rooted read that follows no symlink.
/// The items reach child agents, so a file outside it must never be read.
fn read_foreach_file(worktree: &str, path: &str) -> Result<String, String> {
    validate_foreach_file(path)?;
    let path = path.trim();
    let bytes =
        crate::core::rooted_io::read(std::path::Path::new(worktree), std::path::Path::new(path))
            .map_err(|e| format!("Cannot read foreach file `{path}` inside the worktree: {e}"))?;
    String::from_utf8(bytes).map_err(|_| format!("foreach file `{path}` is not UTF-8"))
}

/// Phase 3b — parse the foreach file content into items. Pure for tests.
/// Must be a JSON array; empty or oversized arrays are explicit errors (an
/// empty work-list almost always means the upstream step misfired).
pub fn parse_foreach_items(content: &str) -> Result<Vec<serde_json::Value>, String> {
    let v: serde_json::Value = serde_json::from_str(content)
        .map_err(|e| format!("foreach file is not valid JSON: {e}"))?;
    let arr = v
        .as_array()
        .ok_or("foreach file must contain a JSON ARRAY of task items")?;
    if arr.is_empty() {
        return Err(
            "foreach file contains an empty array — nothing to implement (upstream step misfired?)"
                .into(),
        );
    }
    if arr.len() > MAX_FOREACH_ITEMS {
        return Err(format!(
            "foreach file has {} items — exceeds the cap of {MAX_FOREACH_ITEMS}",
            arr.len()
        ));
    }
    Ok(arr.clone())
}

/// Flip économique (2026-06-12) — map an item's `complexity` onto a model
/// tier for the child's Agent steps: low → Economy (cheap model on boilerplate),
/// high → Reasoning, med/absent → None (agent default). Pure for tests.
pub fn tier_for_complexity(complexity: Option<&str>) -> Option<crate::models::ModelTier> {
    match complexity {
        Some("low") => Some(crate::models::ModelTier::Economy),
        Some("high") => Some(crate::models::ModelTier::Reasoning),
        _ => None,
    }
}

/// Flip économique — validate a `mechanical:true` item's `files[]` payload
/// (engine-appliable content planned by triage, approved at the gate).
/// Returns `(path, content)` pairs, or an error string. Guards:
/// - paths must be relative, no `..`, no leading `/`, not under `.git/`
/// - when the item is decided/mocked (has `chosen` or `placeholder`), at
///   least one file's content must carry its `KRONN-…(<id>)` marker (the
///   completeness contract still holds without an agent).
///
/// Pure for tests.
pub fn validate_mechanical_files(
    item: &serde_json::Value,
) -> Result<Vec<(String, String)>, String> {
    let files = item
        .get("files")
        .and_then(|f| f.as_array())
        .ok_or("mechanical item has no `files[]` payload")?;
    if files.is_empty() {
        return Err("mechanical item has an empty `files[]`".into());
    }
    let mut out = Vec::with_capacity(files.len());
    for f in files {
        let path = f
            .get("path")
            .and_then(|p| p.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let content = f
            .get("content")
            .and_then(|c| c.as_str())
            .unwrap_or("")
            .to_string();
        if path.is_empty() || content.is_empty() {
            return Err("mechanical file entry missing `path` or `content`".into());
        }
        if path.starts_with('/')
            || path.split('/').any(|seg| seg == "..")
            || path.starts_with(".git/")
        {
            return Err(format!(
                "mechanical file path rejected (absolute/traversal/.git): `{path}`"
            ));
        }
        out.push((path, content));
    }
    let needs_marker = item.get("chosen").is_some() || item.get("placeholder").is_some();
    if needs_marker {
        let id = item.get("id").and_then(|i| i.as_str()).unwrap_or("");
        let marker = format!("({id})");
        if id.is_empty() || !out.iter().any(|(_, c)| c.contains(&marker)) {
            return Err(format!(
                "mechanical decided/mocked item `{id}` must embed its KRONN-…({id}) marker in one of its files"
            ));
        }
    }
    Ok(out)
}

/// Phase 3b — aggregate per-item outcomes into (status, signal). Pure for tests.
pub fn aggregate_foreach(succeeded: usize, failed: usize) -> (&'static str, &'static str) {
    if failed == 0 {
        ("OK", "OK")
    } else if succeeded == 0 {
        ("SUBWF_FAILED", "SUBWF_FAILED")
    } else {
        ("PARTIAL", "PARTIAL")
    }
}

/// 2026-06-24 — expose the current foreach item to the CHILD's template engine
/// as `{{current_task.<field>}}`, mirroring the `.kronn/current_task.json` file
/// name (so an ApiCall path can be `/pulls/{{current_task.number}}/reviews`
/// without an extra read step). Top-level scalars stringify directly
/// (`number` → "1234", bool → "true"); nested arrays/objects render as compact
/// JSON; the whole item is also available as `{{current_task}}`. These land as
/// string-valued top-level keys in the child's `trigger_context`, which the
/// runner's generic injector ([`inject_trigger_context`]) turns into template
/// vars. Pure for tests.
pub fn current_task_template_vars(item: &serde_json::Value) -> Vec<(String, String)> {
    let mut out = vec![("current_task".to_string(), item.to_string())];
    if let Some(obj) = item.as_object() {
        for (k, v) in obj {
            let s = match v {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Null => String::new(),
                other => other.to_string(),
            };
            out.push((format!("current_task.{k}"), s));
        }
    }
    out
}

fn foreach_item_id(item: &serde_json::Value, index: usize) -> String {
    for key in ["id", "number", "key"] {
        if let Some(value) = item.get(key) {
            let id = match value {
                serde_json::Value::String(value) => value.trim().to_string(),
                serde_json::Value::Number(value) => value.to_string(),
                _ => String::new(),
            };
            if !id.is_empty() {
                return id;
            }
        }
    }
    format!("index:{index}")
}

/// Phase 3b — sequential per-item fan-out of the child workflow over the
/// items of `foreach_file` (workspace-relative JSON array). Each iteration
/// writes the item to `.kronn/current_task.json` (shared worktree) so the
/// child's prompts read ONLY their slice, then re-enters the runner. A failed
/// item doesn't stop the loop (PARTIAL surfaces it); parent cancel is honoured
/// between items.
/// A2 — durable per-item done marker on the PARENT run, written only AFTER a
/// durable effect (commit landed / child Success). Best-effort: child rows and
/// the git ledger remain the reconciliation sources at resume.
async fn record_foreach_done(
    state: &crate::AppState,
    parent_run_id: &str,
    step_name: &str,
    entry: serde_json::Value,
) {
    let (rid, sname) = (parent_run_id.to_string(), step_name.to_string());
    if let Err(e) = state
        .db
        .with_conn(move |conn| crate::db::workflows::append_foreach_done(conn, &rid, &sname, entry))
        .await
    {
        tracing::warn!(target: "kronn::sub_workflow", "foreach done-set write failed: {e}");
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_foreach(
    state: &crate::AppState,
    parent_run_id: &str,
    child_depth: usize,
    step: &WorkflowStep,
    tokens_config: &TokensConfig,
    agents_config: &AgentsConfig,
    budget: super::runner::SharedBudget,
    parent_workspace: Option<String>,
    target: &str,
    foreach_file: &str,
    start: Instant,
    launch: ChildLaunch<'_>,
) -> StepOutcome {
    let parent_variant = super::shadow::parent_variant(state, parent_run_id).await;
    // The fan-out is defined around the SHARED worktree (the items file +
    // current_task.json + the children's commits all live there).
    let ws = match parent_workspace {
        Some(w) if !w.trim().is_empty() => w,
        _ => return fail(step, start, FOREACH_NEEDS_WORKTREE.into()),
    };
    let content = match read_foreach_file(&ws, foreach_file) {
        Ok(content) => content,
        Err(error) => return fail(step, start, error),
    };
    let items = match parse_foreach_items(&content) {
        Ok(i) => i,
        Err(e) => return fail(step, start, e),
    };

    // Load the child workflow once (same definition for every item).
    let target_for_db = target.to_string();
    let pinned_parent = parent_run_id.to_string();
    // The parent's pinned revision of the child (KT-1096).
    let child_wf = match state
        .db
        .with_conn(move |c| {
            crate::workflows::run_pins::sub_workflow_for(c, &pinned_parent, &target_for_db)
        })
        .await
    {
        // A child disabled when its parent pinned it, or switched off by a
        // human since, is not run under the parent's activation (KT-1037).
        Ok(Ok(Some(w))) if !w.enabled => {
            return fail(
                step,
                start,
                format!(
                    "Sub-workflow `{}` ({target}) is disabled: a human must review and enable it \
                     before its parent can run it.",
                    w.name
                ),
            )
        }
        Ok(Err(reason)) => return fail(step, start, reason),
        Ok(Ok(Some(w))) => w,
        Ok(Ok(None)) => {
            return fail(
                step,
                start,
                format!("Sub-workflow `{target}` not found (deleted? wrong id?)."),
            )
        }
        Err(e) => {
            return fail(
                step,
                start,
                format!("DB error loading sub-workflow `{target}`: {e}"),
            )
        }
    };

    if let Some(error) = undeclared_mapping_error(step, &child_wf) {
        return fail(step, start, error);
    }
    if pinned_to_another_project(&child_wf, launch.parent_project_id) {
        return fail(step, start, foreach_pinned_refusal(&child_wf.name));
    }

    // A2 resume reconciliation — three sources, trusted in this order:
    //   1. git ledger (`[item_id]` commit subjects, checked per-item below)
    //   2. Success child rows (a child that finished right before a crash,
    //      before its done-set entry landed)
    //   3. the done-set in run.state — NEVER trusted alone: an entry that
    //      neither the ledger nor a child row confirms is stale and the
    //      item re-runs (warn below).
    let prior_children = {
        let pid = parent_run_id.to_string();
        state
            .db
            .with_conn(move |c| crate::db::workflows::subworkflow_children(c, &pid))
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(target: "kronn::sub_workflow", parent_run=%parent_run_id, error=%e,
                    "cannot load child rows — reconciliation falls back to the git ledger only");
                Default::default()
            })
    };
    let mut child_done_ids = std::collections::HashSet::new();
    let mut legacy_child_done_indexes = std::collections::HashSet::new();
    let mut interrupted_children_by_id = std::collections::HashMap::new();
    let mut legacy_interrupted_children_by_index = std::collections::HashMap::new();
    // Newest child per item, newest first: an item's latest outcome wins.
    let mut seen_items = std::collections::HashSet::new();
    let mut failed_children = Vec::new();
    let mut waiting_children = Vec::new();
    for child in prior_children
        .into_iter()
        .filter(|child| child.workflow_id == child_wf.id)
    {
        let item_index = child
            .trigger_context
            .as_ref()
            .and_then(|ctx| ctx.get("__subwf_item__"))
            .and_then(serde_json::Value::as_u64)
            .map(|index| index as usize);
        let item_id = child
            .trigger_context
            .as_ref()
            .and_then(|ctx| ctx.get("__subwf_item_id__"))
            .and_then(serde_json::Value::as_str)
            .filter(|id| !id.is_empty())
            .map(String::from);
        let newest = seen_items.insert((item_id.clone(), item_index));
        if let Some(wait) = super::quota_wait::pending_wait(&child) {
            waiting_children.push((child.id.clone(), wait.id.clone(), item_index));
        }
        match child.status {
            RunStatus::Failed if newest => {
                failed_children.push((item_id, item_index, child.id));
            }
            RunStatus::Success => {
                if let Some(id) = item_id {
                    child_done_ids.insert(id);
                } else if let Some(index) = item_index {
                    legacy_child_done_indexes.insert(index);
                }
            }
            // A child waiting for its quota resumes at its step, like an interrupted one.
            RunStatus::Interrupted | RunStatus::WaitingQuota => {
                if let Some(id) = item_id {
                    interrupted_children_by_id.entry(id).or_insert(child);
                } else if let Some(index) = item_index {
                    legacy_interrupted_children_by_index
                        .entry(index)
                        .or_insert(child);
                }
            }
            _ => {}
        }
    }
    let parent_run = {
        let pid = parent_run_id.to_string();
        state
            .db
            .with_conn(move |c| crate::db::workflows::get_run(c, &pid))
            .await
            .ok()
            .flatten()
    };
    // Resuming after a quota wait: the items this pass already failed keep
    // their failure, so each wake does not replay them (duplicate PR comments).
    // Only the wait the parent mirrored marks that pass, not a child left waiting.
    let quota_waiting_index = parent_run
        .as_ref()
        .and_then(|run| super::quota_wait::mirrored_child(&run.state, &step.name))
        .and_then(|(child_id, wait_id)| {
            waiting_children
                .iter()
                .find(|(id, wait, _)| *id == child_id && *wait == wait_id)
                .and_then(|(_, _, index)| *index)
        });
    let mut failed_before_wait_by_id = std::collections::HashMap::new();
    let mut legacy_failed_before_wait_by_index = std::collections::HashMap::new();
    if let Some(waiting_index) = quota_waiting_index {
        for (item_id, item_index, child_id) in failed_children {
            match (item_id, item_index) {
                (_, Some(index)) if index >= waiting_index => {}
                (Some(id), _) => {
                    failed_before_wait_by_id.insert(id, child_id);
                }
                (None, Some(index)) => {
                    legacy_failed_before_wait_by_index.insert(index, child_id);
                }
                (None, None) => {}
            }
        }
    }
    let parent_resumes_quota = parent_run.as_ref().is_some_and(super::quota_wait::can_wait);
    let state_done: std::collections::HashSet<String> = {
        let key = format!("__kronn.foreach_done.{}", step.name);
        parent_run
            .as_ref()
            .and_then(|r| r.state.get(&key).cloned())
            .and_then(|doc| serde_json::from_str::<serde_json::Value>(&doc).ok())
            .and_then(|d| {
                d.get("items").and_then(|i| i.as_array()).map(|items| {
                    items
                        .iter()
                        .filter_map(|e| e.get("id").and_then(|i| i.as_str()).map(String::from))
                        .filter(|i| !i.is_empty())
                        .collect()
                })
            })
            .unwrap_or_default()
    };

    // Written through rooted_io: a symlink planted at `.kronn` or at the file
    // must not redirect the write outside the worktree. Missing `.kronn/`
    // (untracked, so absent from a fresh worktree) is created on the way.
    let ws_root = std::path::Path::new(&ws).to_path_buf();
    let task_file = std::path::Path::new(".kronn/current_task.json");
    let capacity_deadline = capacity_deadline(&budget);
    // The deadline itself (no margin), checked inside each admission.
    let enforced_deadline = budget.deadline().map(|(deadline, _)| deadline);
    let mut results: Vec<serde_json::Value> = Vec::with_capacity(items.len());
    let mut succeeded = 0usize;
    let mut failed = 0usize;
    let mut skipped_for_capacity = 0usize;
    let mut foreach_terminal_stop: Option<String> = None;
    let mut total_tokens = Some(0u64);
    let mut last_child_id: Option<String> = None;
    let mut last_output: Option<String> = None;
    let mut child_quota_wait: Option<crate::models::QuotaWait> = None;

    for (idx, item) in items.iter().enumerate() {
        // Parent cancel between items — stop fan-out, keep what's done.
        if parent_cancelled(launch.cancel) {
            tracing::info!(target: "kronn::sub_workflow", parent_run=%parent_run_id, "foreach cancelled at item {idx}");
            break;
        }

        let item_id = foreach_item_id(item, idx);

        // A quota-waiting child still has steps to run, even once its item
        // reached the ledger: it is reclaimed below, never skipped as done.
        // Its refused step replays whole, as a root run's does (KT-811).
        let quota_waiting_child = interrupted_children_by_id
            .get(&item_id)
            .or_else(|| legacy_interrupted_children_by_index.get(&idx))
            .is_some_and(|child| child.status == RunStatus::WaitingQuota);

        // 2026-06-12 (#3, in-run resume) — skip items ALREADY COMMITTED in
        // this worktree (commit subjects carry `[<id>]`): a Goto-retry of the
        // SubWorkflow step (gate request-changes, SUBWF_FAILED loop) then
        // re-runs ONLY the missing/failed items instead of re-implementing
        // everything. Deterministic, 0 token. An Interrupted parent run also
        // reconciles its persisted children below before continuing.
        if !item_id.is_empty() {
            // KT-1745: the workspace is written by agents; Kronn's own git on it
            // is the pinned, hook-less lane builder.
            let git_done = !quota_waiting_child
                && match crate::core::lane_git::async_git(std::path::Path::new(&ws)) {
                    Ok(mut log) => log
                        .args([
                            "log",
                            "--oneline",
                            "--no-ext-diff",
                            "--fixed-strings",
                            "--grep",
                            &format!("[{item_id}]"),
                        ])
                        .output()
                        .await
                        .map(|o| o.status.success() && !o.stdout.is_empty())
                        .unwrap_or(false),
                    Err(_) => false,
                };
            if git_done
                || child_done_ids.contains(&item_id)
                || legacy_child_done_indexes.contains(&idx)
            {
                tracing::info!(target: "kronn::sub_workflow", parent_run=%parent_run_id, item=%idx, item_id=%item_id,
                    source = if git_done { "git-ledger" } else { "child-row" },
                    "foreach: item already done — skipping");
                succeeded += 1;
                results.push(json!({ "item": idx, "id": item_id, "child_run_id": null, "status": "SkippedAlreadyDone" }));
                record_foreach_done(state, parent_run_id, &step.name,
                    json!({"idx": idx, "id": item_id, "status": "SkippedAlreadyDone", "child_run_id": null})).await;
                continue;
            }
            if state_done.contains(&item_id) {
                tracing::warn!(target: "kronn::sub_workflow", parent_run=%parent_run_id, item=%idx, item_id=%item_id,
                    "foreach: done-set entry not confirmed by git ledger or a Success child row — stale marker ignored, re-running the item");
            }
        }
        let failed_before_wait = if item_id.is_empty() {
            None
        } else {
            failed_before_wait_by_id.remove(&item_id)
        }
        .or_else(|| legacy_failed_before_wait_by_index.remove(&idx));
        if let Some(child_id) = failed_before_wait {
            tracing::info!(target: "kronn::sub_workflow", parent_run=%parent_run_id, item=%idx, item_id=%item_id, child_run=%child_id,
                "foreach: item failed before the quota wait — counted, not replayed");
            failed += 1;
            results.push(
                json!({ "item": idx, "id": item_id, "child_run_id": child_id, "status": "Failed" }),
            );
            continue;
        }

        // Flip économique (2026-06-12) — `mechanical:true` items whose content
        // was fully planned by triage (`files[]`, human-approved at the gate)
        // are applied by the ENGINE: write + commit, ZERO agent run. Any
        // validation problem falls back to the normal agent path (graceful).
        if !quota_waiting_child && item.get("mechanical").and_then(|m| m.as_bool()) == Some(true) {
            match validate_mechanical_files(item) {
                Ok(files) => {
                    let mut write_err = None;
                    for (rel, content) in &files {
                        if let Err(e) = crate::core::rooted_io::write(
                            &ws_root,
                            std::path::Path::new(rel),
                            content.as_bytes(),
                        ) {
                            write_err = Some(format!("{rel}: {e}"));
                            break;
                        }
                    }
                    if let Some(e) = write_err {
                        tracing::warn!(target: "kronn::sub_workflow", item_id=%item_id, "mechanical write failed ({e}) — falling back to agent");
                    } else {
                        // Journal + commit (deterministic, mirrors the child's commit step).
                        let what = item.get("what").and_then(|w| w.as_str()).unwrap_or("");
                        let _ = crate::core::rooted_io::append(
                            &ws_root,
                            std::path::Path::new(".kronn/decisions.md"),
                            format!("\n[{item_id}] engine-applied (mechanical): {what}\n")
                                .as_bytes(),
                        );
                        let mut add = vec!["add".to_string(), ".kronn/decisions.md".to_string()];
                        add.extend(files.iter().map(|(p, _)| p.clone()));
                        if let Ok(mut stage) =
                            crate::core::lane_git::async_git(std::path::Path::new(&ws))
                        {
                            let _ = stage.args(add.iter().map(|s| s.as_str())).output().await;
                        }
                        let subject =
                            format!("Kronn AutoPilot [{item_id}] — mechanical (engine-applied)");
                        let body = files
                            .iter()
                            .map(|(p, _)| p.as_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                        let commit =
                            match crate::core::lane_git::async_git(std::path::Path::new(&ws)) {
                                Ok(mut commit) => {
                                    commit
                                        .args([
                                            "-c",
                                            "user.email=autopilot@kronn.local",
                                            "-c",
                                            "user.name=Kronn AutoPilot",
                                            "commit",
                                            "--no-verify",
                                            "-m",
                                            &subject,
                                            "-m",
                                            &body,
                                        ])
                                        .output()
                                        .await
                                }
                                Err(refusal) => Err(std::io::Error::other(refusal)),
                            };
                        let committed = commit.map(|o| o.status.success()).unwrap_or(false);
                        if committed {
                            tracing::info!(target: "kronn::sub_workflow", item_id=%item_id, files=files.len(), "mechanical item engine-applied (0 tokens)");
                            succeeded += 1;
                            results.push(json!({ "item": idx, "id": item_id, "child_run_id": null, "status": "MechanicalApplied", "files": files.len() }));
                            record_foreach_done(state, parent_run_id, &step.name,
                                json!({"idx": idx, "id": item_id, "status": "MechanicalApplied", "child_run_id": null})).await;
                            continue;
                        }
                        tracing::warn!(target: "kronn::sub_workflow", item_id=%item_id, "mechanical commit failed — falling back to agent");
                    }
                }
                Err(reason) => {
                    tracing::info!(target: "kronn::sub_workflow", item_id=%item_id, "mechanical not engine-appliable ({reason}) — agent path");
                }
            }
        }

        // Expose the item to the child via the shared worktree.
        if let Err(e) = crate::core::rooted_io::write(
            &ws_root,
            task_file,
            serde_json::to_string_pretty(item)
                .unwrap_or_default()
                .as_bytes(),
        ) {
            // A per-item infra hiccup (transient FS error on ONE item) must NOT
            // abort the whole sweep — record it as a failed item and move on so
            // the remaining items still get processed. Only a pre-loop
            // catastrophic error (bad child workflow, unreadable foreach file)
            // aborts; inside the loop the sole early-out is parent cancellation.
            tracing::warn!(target: "kronn::sub_workflow", item=%idx, item_id=%item_id, "foreach: cannot write current_task.json ({e}) — skipping this item");
            failed += 1;
            results.push(json!({ "item": idx, "id": item_id, "child_run_id": null, "status": "SkippedWriteError", "error": e.to_string() }));
            continue;
        }

        // Build the child's trigger_context: the fan-out bookkeeping keys PLUS
        // the item flattened to `current_task.<field>` string vars so the
        // child's step templates can interpolate the item directly
        // (`{{current_task.number}}`) instead of only reading the file.
        let mut tctx = serde_json::Map::new();
        tctx.insert("__subwf_depth__".into(), json!(child_depth));
        tctx.insert("__subwf_item__".into(), json!(idx));
        tctx.insert("__subwf_item_id__".into(), json!(item_id));
        if parent_resumes_quota {
            tctx.insert(super::quota_wait::PARENT_RESUMES_KEY.into(), json!(true));
        }
        if let Some(variant) = &parent_variant {
            tctx.insert(super::shadow::VARIANT_KEY.into(), json!(variant));
        }
        for (k, v) in current_task_template_vars(item) {
            tctx.insert(k, serde_json::Value::String(v));
        }

        let interrupted_child = interrupted_children_by_id
            .remove(&item_id)
            .or_else(|| legacy_interrupted_children_by_index.remove(&idx));
        let child_id = interrupted_child
            .as_ref()
            .map_or_else(|| Uuid::new_v4().to_string(), |child| child.id.clone());
        // Mappings may read the current item as `{{current_task.*}}`.
        let mut item_ctx = launch.ctx.clone();
        for (k, v) in current_task_template_vars(item) {
            item_ctx.set(k, v);
        }
        let snapshot = match render_child_variables(step, &item_ctx) {
            Ok(supplied) => {
                prepare_child_snapshot(
                    state,
                    &child_wf,
                    &child_id,
                    supplied,
                    launch.parent_project_id,
                )
                .await
            }
            Err(error) => Err(error),
        };
        let concurrency_key = match snapshot {
            Ok(prepared) => {
                insert_snapshot_marker(&mut tctx, prepared.snapshot);
                prepared.concurrency_key
            }
            Err(error) => {
                tracing::warn!(target: "kronn::sub_workflow", item=%idx, item_id=%item_id, "foreach: child variables not prepared ({error}) — skipping this item");
                failed += 1;
                results.push(json!({ "item": idx, "id": item_id, "child_run_id": null, "status": "SkippedVariableError", "error": error }));
                continue;
            }
        };

        let trigger_context = serde_json::Value::Object(tctx);
        let mut resumed = false;
        let mut child_run = if let Some(mut child) = interrupted_child {
            child.trigger_context = Some(trigger_context.clone());
            // Re-rendered key, persisted with the claim: a child interrupted
            // before keys were stored must not resume outside its bucket.
            child.concurrency_key = concurrency_key;
            let claim = std::sync::Arc::new(tokio::sync::Mutex::new(child));
            let claimed = wait_for_capacity(launch.cancel, capacity_deadline, || {
                let claim = claim.clone();
                async move {
                    let mut child = claim.lock().await;
                    super::runner::try_claim_interrupted_run_row(
                        state,
                        &mut child,
                        enforced_deadline,
                    )
                    .await
                }
            })
            .await;
            let child = claim.lock().await.clone();
            match claimed {
                Ok(Ok(())) => {}
                Ok(Err(reason)) => {
                    tracing::warn!(target: "kronn::sub_workflow", parent_run=%parent_run_id, child_run=%child.id, item=%idx,
                        "foreach: interrupted child still refused by its concurrency limit ({reason}) — skipping this item");
                    failed += 1;
                    skipped_for_capacity += 1;
                    results.push(json!({ "item": idx, "id": item_id, "child_run_id": child.id, "status": "SkippedConcurrencyLimit", "error": reason }));
                    continue;
                }
                Err(e) => {
                    tracing::warn!(target: "kronn::sub_workflow", parent_run=%parent_run_id, child_run=%child.id, item=%idx, error=%e,
                        "foreach: interrupted child could not be claimed");
                    failed += 1;
                    results.push(json!({ "item": idx, "id": item_id, "child_run_id": child.id, "status": "ResumeClaimFailed", "error": e.to_string() }));
                    continue;
                }
            }
            resumed = true;
            child
        } else {
            let now = Utc::now();
            let child = WorkflowRun {
                outcome: None,
                id: child_id.clone(),
                workflow_id: child_wf.id.clone(),
                status: RunStatus::Pending,
                trigger_context: Some(trigger_context),
                step_results: vec![],
                tokens_used: 0,
                shadow_tokens_used: 0,
                workspace_path: None,
                started_at: now,
                finished_at: None,
                run_type: "subworkflow".into(),
                batch_total: 0,
                batch_completed: 0,
                batch_failed: 0,
                batch_no_response: 0,
                batch_name: None,
                parent_run_id: Some(parent_run_id.to_string()),
                state: Default::default(),
                produced_branches: vec![],
                concurrency_key,
                triggered_by_run_id: None,
                project_id: child_project_id(&child_wf, launch.parent_project_id),
                parent_workflow_id: None,
                parent_workflow_name: None,
                parent_run_started_at: None,
            };
            // Another run of the child workflow may hold its slot: wait for it
            // (bounded by the parent's timeout) rather than skip the item.
            let admitted = wait_for_capacity(launch.cancel, capacity_deadline, || {
                let to_insert = child.clone();
                let admission = child_wf.clone();
                async move {
                    state
                        .db
                        .with_conn(move |c| {
                            crate::workflows::concurrency::insert_child_within_limit(
                                c,
                                &admission,
                                &to_insert,
                                enforced_deadline,
                            )
                        })
                        .await
                }
            })
            .await;
            match admitted {
                Ok(Ok(())) => {}
                Ok(Err(reason)) => {
                    tracing::warn!(target: "kronn::sub_workflow", item=%idx, item_id=%item_id, "foreach: child refused by its concurrency limit ({reason}) — skipping this item");
                    failed += 1;
                    skipped_for_capacity += 1;
                    results.push(json!({ "item": idx, "id": item_id, "child_run_id": null, "status": "SkippedConcurrencyLimit", "error": reason }));
                    continue;
                }
                Err(e) => {
                    tracing::warn!(target: "kronn::sub_workflow", item=%idx, item_id=%item_id, "foreach: cannot create child run row ({e}) — skipping this item");
                    failed += 1;
                    results.push(json!({ "item": idx, "id": item_id, "child_run_id": null, "status": "SkippedDbError", "error": e.to_string() }));
                    continue;
                }
            }
            child
        };
        tracing::info!(target: "kronn::sub_workflow", parent_run=%parent_run_id, child_run=%child_run.id, item=%idx, item_id=%item_id, resumed,
            "foreach: entering child");

        // Flip économique — tier routing: low-complexity items run their Agent
        // steps on the Economy tier (cheap model), high on Reasoning. Only
        // overrides steps WITHOUT an explicit tier (author choice wins).
        let mut wf_for_item = child_wf.clone();
        if let Some(tier) = tier_for_complexity(item.get("complexity").and_then(|c| c.as_str())) {
            for s in wf_for_item
                .steps
                .iter_mut()
                .filter(|s| matches!(s.step_type, crate::models::StepType::Agent))
            {
                match s.agent_settings.as_mut() {
                    Some(st) if st.tier.is_none() => st.tier = Some(tier),
                    None => {
                        s.agent_settings = Some(crate::models::AgentSettings {
                            fallback: None,
                            tools: None,
                            model: None,
                            tier: Some(tier),
                            reasoning_effort: None,
                            max_tokens: None,
                            connection_id: None,
                            owner_browser: None,
                        })
                    }
                    _ => {}
                }
            }
        }

        let exec_res = Box::pin(crate::workflows::runner::execute_run(
            state.clone(),
            &wf_for_item,
            &mut child_run,
            tokens_config,
            agents_config,
            None,
            Some(budget.clone()),
            Some(ws.clone()),
        ))
        .await;
        if let Err(e) = exec_res {
            tracing::warn!(target: "kronn::sub_workflow", child_run=%child_run.id, "foreach child errored: {e}");
        }

        let ok = matches!(child_run.status, RunStatus::Success);
        // Neither a success nor a failure yet: the parent waits with it.
        let quota_wait = super::quota_wait::pending_wait(&child_run).cloned();
        if ok {
            succeeded += 1;
        } else if quota_wait.is_none() {
            failed += 1;
        }
        let child_tokens = measured_run_tokens(&child_run);
        total_tokens = total_tokens
            .zip(child_tokens)
            .map(|(a, b)| a.saturating_add(b));
        last_output = child_run
            .step_results
            .last()
            .map(|s| s.answer().to_string());
        last_child_id = Some(child_run.id.clone());
        // Surface per-child cost/timing so the parent run's foreach table can
        // show tokens + duration per sub-run (else the UI only has the aggregate).
        // duration_ms is OMITTED when the child never finished (no finished_at) —
        // consistent with the read-time backfill, and never fabricates a duration
        // from `now()` for an unfinished/errored child (the UI then shows "—").
        let mut item = json!({
            "item": idx,
            "id": item_id,
            "child_run_id": child_run.id,
            "status": format!("{:?}", child_run.status),
            "tokens": child_tokens,
        });
        if let Some(finished_at) = child_run.finished_at {
            let duration_ms = finished_at
                .signed_duration_since(child_run.started_at)
                .num_milliseconds()
                .max(0) as u64;
            item["duration_ms"] = json!(duration_ms);
        }
        results.push(item);
        // Done ONLY on child Success — a Failed child must be re-attempted
        // by a resume, never skipped on the strength of a stale marker.
        if ok {
            record_foreach_done(state, parent_run_id, &step.name,
                json!({"idx": idx, "id": item_id, "status": "Success", "child_run_id": child_run.id})).await;
        }
        // A terminal stop ends the whole tree: no further item is dispatched.
        if let Some(reason) = crate::workflows::safety::run_terminal_stop(&child_run) {
            foreach_terminal_stop = Some(reason);
            break;
        }
        // The next items would meet the same provider limit.
        if quota_wait.is_some() {
            child_quota_wait = quota_wait;
            break;
        }
    }
    let _ = crate::core::rooted_io::remove(&ws_root, task_file); // best-effort cleanup

    let (status_str, signal) = aggregate_foreach(succeeded, failed);
    let skipped_note = if skipped_for_capacity > 0 {
        format!(", dont {skipped_for_capacity} sautée(s) faute de place (limite de concurrence)")
    } else {
        String::new()
    };
    let waiting_note = if child_quota_wait.is_some() {
        ", 1 en attente de quota fournisseur"
    } else {
        ""
    };
    let summary = format!(
        "Sous-workflow « {} » × {} tâche(s) → {} ok / {} échec(s){}{} ({})",
        child_wf.name,
        results.len(),
        succeeded,
        failed,
        skipped_note,
        waiting_note,
        tokens_label(total_tokens),
    );
    let data = json!({
        "mode": "foreach",
        "child_workflow_id": child_wf.id,
        "total": results.len(),
        "succeeded": succeeded,
        "failed": failed,
        "skipped_concurrency_limit": skipped_for_capacity,
        "waiting_quota": child_quota_wait.is_some(),
        "items": results,
        "child_run_id": last_child_id,
        "last_output": last_output,
    });
    // SKIPPED is branchable on its own: a step with skipped items never
    // reports a plain OK (aggregate_foreach already gives PARTIAL or failed).
    let signals: Vec<&str> = if skipped_for_capacity > 0 {
        vec![signal, "SKIPPED"]
    } else {
        vec![signal]
    };
    let output =
        super::step_output_format::format_step_output(data, status_str, &summary, None, &signals);
    let condition_action = super::steps::evaluate_conditions(&step.on_result, &output);
    let condition_result = condition_action.as_ref().map(|a| match a {
        crate::models::ConditionAction::Stop => "Stop".to_string(),
        crate::models::ConditionAction::Skip => "Skip".to_string(),
        crate::models::ConditionAction::Goto { step_name, .. } => format!("Goto:{step_name}"),
    });

    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            // PARTIAL (some items ok) is SUCCESS at the step level — the run
            // must reach pr_draft so the failure is DOCUMENTED in the PR body
            // (run-4 live finding: 12/13 ok killed the whole run + lost the
            // draft). The PARTIAL signal stays branchable via on_result for
            // workflows that want to retry instead. All-failed stays Failed.
            // A waiting child reads as Failed here; the runner turns it into
            // the parent's own wait.
            status: if succeeded > 0 && child_quota_wait.is_none() {
                RunStatus::Success
            } else {
                RunStatus::Failed
            },
            output,
            tokens_used: total_tokens,
            duration_ms: start.elapsed().as_millis() as u64,
            started_at: None,
            condition_result,
            envelope_detected: Some(true),
            step_kind: None,
            step_agent: None,
            step_model: None,
            step_api_plugin_slug: None,
            step_api_endpoint_path: None,
            is_rollback: false,
            child_run_id: last_child_id,
            agent_provenance: None,
            native_tool_calls: Box::default(),
            cached_prompt_tokens: None,
            cache_write_prompt_tokens: None,
            last_activity: None,
            quota_wait: child_quota_wait,
            terminal_stop: foreach_terminal_stop,
            output_bytes: None,
            output_truncated: None,
            output_preview: None,
        },
        condition_action,
    }
}

/// SubWorkflow is forbidden in an `on_failure` rollback chain (spec arbitrage
/// B + save-validation). This is the defence-in-depth path for a hand-edited
/// JSON that slipped a SubWorkflow into `on_failure`: fail loudly, never
/// recurse from a compensation step.
pub fn forbidden_in_rollback(step: &WorkflowStep) -> StepOutcome {
    fail(
        step,
        Instant::now(),
        "SubWorkflow n'est pas autorisé dans une chaîne on_failure (rollback) — un sous-pipeline en compensation invite aux boucles/deadlocks.".into(),
    )
}

/// A child run's total is known only when every one of its steps was measured.
fn measured_run_tokens(run: &WorkflowRun) -> Option<u64> {
    run.step_results
        .iter()
        .all(|step| step.tokens_used.is_some())
        .then_some(run.tokens_used)
}

fn tokens_label(tokens: Option<u64>) -> String {
    match tokens {
        Some(tokens) => format!("{tokens} tokens"),
        None => "tokens non mesurés".to_string(),
    }
}

fn fail(step: &WorkflowStep, start: Instant, msg: String) -> StepOutcome {
    StepOutcome {
        result: StepResult {
            step_name: step.name.clone(),
            status: RunStatus::Failed,
            output: msg,
            tokens_used: Some(0),
            duration_ms: start.elapsed().as_millis() as u64,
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

/// True when recursing one level below `current_depth` would exceed the cap.
/// Pure (the executor itself needs `AppState`, so this carries the rule for
/// unit testing). Runtime backstop to the save-time static depth check.
/// Saturating: the depth comes from the run's trigger context.
pub(crate) fn child_depth_exceeds(current_depth: usize) -> bool {
    current_depth.saturating_add(1) > MAX_SUBWORKFLOW_DEPTH
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::child_depth_exceeds;
    use super::{aggregate_foreach, parse_foreach_items, MAX_SUBWORKFLOW_DEPTH};

    // ── A2 — foreach resume reconciliation (3 sources) ──────────────────

    fn step_json(v: serde_json::Value) -> crate::models::WorkflowStep {
        serde_json::from_value(v).expect("minimal step JSON")
    }

    /// Parent Running run + trivial JsonData child workflow + a git-init'd
    /// worktree holding `tasks.json` with items T1/T2. Returns everything a
    /// reconciliation test needs to call `execute_sub_workflow_step`.
    async fn foreach_fixture() -> (
        crate::AppState,
        crate::models::TokensConfig,
        crate::models::AgentsConfig,
        tempfile::TempDir,
        crate::models::WorkflowStep,
    ) {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
        let cfg = crate::core::config::default_config();
        let tokens = cfg.tokens.clone();
        let agents = cfg.agents.clone();
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(cfg));
        let state = crate::AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);

        // Child workflow: deterministic JsonData steps — no LLM, no project.
        let child_wf = crate::models::Workflow {
            refs: Default::default(),
            retention: None,
            project_scope: None,
            pinned: false,
            id: "child-wf".into(),
            name: "child".into(),
            project_id: None,
            trigger: crate::models::WorkflowTrigger::Manual,
            steps: vec![
                step_json(serde_json::json!({
                    "name": "prepare", "step_type": {"type": "JsonData"},
                    "json_data_payload": { "phase": "prepared" },
                })),
                step_json(serde_json::json!({
                    "name": "finish", "step_type": {"type": "JsonData"},
                    "json_data_payload": { "done": true },
                })),
            ],
            actions: vec![],
            safety: crate::models::WorkflowSafety {
                sandbox: false,
                max_files: None,
                max_lines: None,
                require_approval: false,
            },
            workspace_config: None,
            concurrency_limit: None,
            concurrency_key: None,
            guards: None,
            artifacts: Default::default(),
            on_failure: vec![],
            exec_allowlist: vec![],
            variables: vec![],
            enabled: true,
            created_at: chrono::Utc::now(),
            updated_at: chrono::Utc::now(),
        };
        let parent_run = crate::models::WorkflowRun {
            outcome: None,
            id: "parent-run".into(),
            workflow_id: "parent-wf".into(),
            status: crate::models::RunStatus::Running,
            trigger_context: None,
            step_results: vec![],
            tokens_used: 0,
            shadow_tokens_used: 0,
            workspace_path: None,
            started_at: chrono::Utc::now(),
            finished_at: None,
            run_type: "linear".into(),
            batch_total: 0,
            batch_completed: 0,
            batch_failed: 0,
            batch_no_response: 0,
            batch_name: None,
            parent_run_id: None,
            state: Default::default(),
            produced_branches: vec![],
            concurrency_key: None,
            triggered_by_run_id: None,
            project_id: None,
            parent_workflow_id: None,
            parent_workflow_name: None,
            parent_run_started_at: None,
        };
        // FK: the parent run's workflow row must exist too.
        let mut parent_wf = child_wf.clone();
        parent_wf.id = "parent-wf".into();
        state
            .db
            .with_conn(move |c| {
                crate::db::workflows::insert_workflow(c, &child_wf)?;
                crate::db::workflows::insert_workflow(c, &parent_wf)?;
                crate::db::workflows::insert_run(c, &parent_run)
            })
            .await
            .unwrap();

        // Worktree stand-in: a real git repo with the items file.
        let ws = tempfile::TempDir::new().unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.email=t@t", "-c", "user.name=t"])
                .args(args)
                .current_dir(ws.path())
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "git {args:?}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-q"]);
        std::fs::create_dir_all(ws.path().join(".kronn")).unwrap();
        std::fs::write(
            ws.path().join("tasks.json"),
            r#"[{"id":"T1","what":"a"},{"id":"T2","what":"b"}]"#,
        )
        .unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "init"]);

        let step = step_json(serde_json::json!({
            "name": "fanout", "step_type": {"type": "SubWorkflow"},
            "sub_workflow_id": "child-wf",
            "sub_workflow_foreach_file": "tasks.json",
        }));
        (state, tokens, agents, ws, step)
    }

    async fn run_foreach(
        state: &crate::AppState,
        tokens: &crate::models::TokensConfig,
        agents: &crate::models::AgentsConfig,
        ws: &tempfile::TempDir,
        step: &crate::models::WorkflowStep,
    ) -> serde_json::Value {
        let ctx = crate::workflows::template::TemplateContext::new();
        let outcome = super::execute_sub_workflow_step(
            state,
            "parent-run",
            0,
            step,
            tokens,
            agents,
            budget_with_timeout(3600),
            Some(ws.path().to_string_lossy().to_string()),
            super::ChildLaunch {
                ctx: &ctx,
                parent_variables: &[],
                parent_project_id: None,
                cancel: None,
            },
        )
        .await;
        assert_eq!(
            outcome.result.status,
            crate::models::RunStatus::Success,
            "foreach must succeed: {}",
            outcome.result.output
        );
        crate::workflows::step_output_format::parse_envelope_for_test(&outcome.result.output)
            ["data"]
            .clone()
    }

    async fn child_rows_for(state: &crate::AppState, item_id: &str) -> usize {
        let iid = item_id.to_string();
        state
            .db
            .with_conn(move |c| {
                let mut stmt = c.prepare(
                    "SELECT trigger_context FROM workflow_runs WHERE parent_run_id = 'parent-run'",
                )?;
                let rows = stmt.query_map([], |r| r.get::<_, Option<String>>(0))?;
                let mut n = 0;
                for row in rows {
                    if row?
                        .as_deref()
                        .map(|t| t.contains(&format!("\"{iid}\"")))
                        .unwrap_or(false)
                    {
                        n += 1;
                    }
                }
                Ok(n)
            })
            .await
            .unwrap()
    }

    /// KT-1037: a disabled child is refused by its parent, single and
    /// foreach alike, with a reason that sends the user to enable it.
    #[tokio::test]
    async fn a_disabled_child_is_refused_by_its_parent() {
        let (state, tokens, agents, ws, foreach_step) = foreach_fixture().await;
        state
            .db
            .with_conn(|c| {
                c.execute("UPDATE workflows SET enabled = 0 WHERE id = 'child-wf'", [])?;
                Ok(())
            })
            .await
            .unwrap();
        let single_step = step_json(serde_json::json!({
            "name": "child", "step_type": {"type": "SubWorkflow"},
            "sub_workflow_id": "child-wf",
        }));
        for step in [&single_step, &foreach_step] {
            let ctx = crate::workflows::template::TemplateContext::new();
            let outcome = super::execute_sub_workflow_step(
                &state,
                "parent-run",
                0,
                step,
                &tokens,
                &agents,
                crate::workflows::runner::SharedBudget::root(50),
                Some(ws.path().to_string_lossy().to_string()),
                super::ChildLaunch {
                    ctx: &ctx,
                    parent_variables: &[],
                    parent_project_id: None,
                    cancel: None,
                },
            )
            .await;
            assert_eq!(outcome.result.status, crate::models::RunStatus::Failed);
            assert!(
                outcome.result.output.contains("is disabled"),
                "{}",
                outcome.result.output
            );
        }
        assert_eq!(
            child_rows_for(&state, "T1").await,
            0,
            "no child run started"
        );
    }

    #[tokio::test]
    async fn foreach_skips_items_already_in_the_git_ledger() {
        let (state, tokens, agents, ws, step) = foreach_fixture().await;
        // The crash happened after T1's commit landed.
        let out = std::process::Command::new("git")
            .args([
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "Kronn AutoPilot [T1] done",
            ])
            .current_dir(ws.path())
            .output()
            .unwrap();
        assert!(out.status.success());

        let data = run_foreach(&state, &tokens, &agents, &ws, &step).await;
        let items = data["items"].as_array().unwrap();
        assert_eq!(
            items[0]["status"], "SkippedAlreadyDone",
            "T1 confirmed by the ledger"
        );
        assert_eq!(items[1]["status"], "Success", "T2 ran its child");
        assert_eq!(
            child_rows_for(&state, "T1").await,
            0,
            "no duplicate child for T1"
        );
        assert_eq!(child_rows_for(&state, "T2").await, 1);
    }

    #[tokio::test]
    async fn foreach_rebuilds_from_a_success_child_row_without_duplicating() {
        let (state, tokens, agents, ws, step) = foreach_fixture().await;
        // Crash window: T1's child finished (row Success) but the parent died
        // BEFORE writing the done-set entry — and its child made no commit.
        state.db.with_conn(|c| {
            c.execute(
                "INSERT INTO workflow_runs (id, workflow_id, status, run_type, parent_run_id, trigger_context, started_at)
                 VALUES ('pre-child', 'child-wf', 'Success', 'subworkflow', 'parent-run',
                         '{\"__subwf_item_id__\":\"T1\"}', datetime('now'))",
                [],
            ).map_err(Into::into)
        }).await.unwrap();

        let data = run_foreach(&state, &tokens, &agents, &ws, &step).await;
        let items = data["items"].as_array().unwrap();
        assert_eq!(
            items[0]["status"], "SkippedAlreadyDone",
            "T1 rebuilt from the child row"
        );
        assert_eq!(items[1]["status"], "Success");
        assert_eq!(
            child_rows_for(&state, "T1").await,
            1,
            "only the pre-crash child — no duplicate"
        );
    }

    #[tokio::test]
    async fn foreach_ignores_a_stale_done_set_entry_and_reruns_the_item() {
        let (state, tokens, agents, ws, step) = foreach_fixture().await;
        // A done-set entry NOBODY confirms (no commit, no child row) — e.g. a
        // hand-edited or corrupted state. Trusting it would silently drop T1.
        state.db.with_conn(|c| {
            crate::db::workflows::set_run_state_key(
                c, "parent-run", "__kronn.foreach_done.fanout",
                r#"{"v":1,"items":[{"idx":0,"id":"T1","status":"Success","child_run_id":"ghost"}]}"#,
                &[crate::models::RunStatus::Running],
            ).map(|_| ())
        }).await.unwrap();

        let data = run_foreach(&state, &tokens, &agents, &ws, &step).await;
        let items = data["items"].as_array().unwrap();
        assert_eq!(
            items[0]["status"], "Success",
            "stale marker ignored — T1 re-ran"
        );
        assert_eq!(
            child_rows_for(&state, "T1").await,
            1,
            "T1 got a real child this time"
        );
    }

    #[tokio::test]
    async fn foreach_resume_uses_item_index_and_continues_the_interrupted_child() {
        let (state, tokens, agents, ws, step) = foreach_fixture().await;
        std::fs::write(
            ws.path().join("tasks.json"),
            r#"[{"number":1871},{"number":1872}]"#,
        )
        .unwrap();

        state
            .db
            .with_conn(|c| {
                c.execute(
                    "INSERT INTO workflow_runs
                     (id, workflow_id, status, run_type, parent_run_id,
                      trigger_context, step_results_json, started_at, finished_at)
                     VALUES
                     ('done-child', 'child-wf', 'Success', 'subworkflow', 'parent-run',
                      '{\"__subwf_item__\":0,\"__subwf_item_id__\":\"\"}', '[]',
                      datetime('now'), datetime('now'))",
                    [],
                )?;
                c.execute(
                    "INSERT INTO workflow_runs
                     (id, workflow_id, status, run_type, parent_run_id,
                      trigger_context, step_results_json, started_at, finished_at)
                     VALUES
                     ('interrupted-child', 'child-wf', 'Interrupted', 'subworkflow', 'parent-run',
                      '{\"__subwf_item__\":1,\"__subwf_item_id__\":\"\"}',
                      '[{\"step_name\":\"prepare\",\"status\":\"Success\",\"output\":\"done\",\"tokens_used\":0,\"duration_ms\":1}]',
                      datetime('now'), datetime('now'))",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let data = run_foreach(&state, &tokens, &agents, &ws, &step).await;
        let items = data["items"].as_array().unwrap();
        assert_eq!(items[0]["status"], "SkippedAlreadyDone");
        assert_eq!(items[0]["id"], "1871");
        assert_eq!(items[1]["status"], "Success");
        assert_eq!(items[1]["child_run_id"], "interrupted-child");

        let children = state
            .db
            .with_conn(|c| crate::db::workflows::subworkflow_children(c, "parent-run"))
            .await
            .unwrap();
        assert_eq!(
            children.len(),
            2,
            "resume must not create duplicate children"
        );
        let resumed = children
            .iter()
            .find(|child| child.id == "interrupted-child")
            .unwrap();
        assert_eq!(resumed.status, crate::models::RunStatus::Success);
        assert_eq!(
            resumed
                .step_results
                .iter()
                .map(|result| result.step_name.as_str())
                .collect::<Vec<_>>(),
            vec!["prepare", "finish"],
            "the interrupted child continues after its persisted step"
        );
        assert!(
            resumed
                .state
                .contains_key(crate::workflows::runner::RUN_RESUME_HISTORY_KEY),
            "the child keeps a durable resume trail for the UI"
        );
    }

    #[test]
    fn depth_guard_allows_up_to_cap_and_refuses_beyond() {
        // From depth 0 we can descend until the child reaches the cap.
        assert!(!child_depth_exceeds(0));
        assert!(!child_depth_exceeds(MAX_SUBWORKFLOW_DEPTH - 1)); // child == cap, allowed
        assert!(child_depth_exceeds(MAX_SUBWORKFLOW_DEPTH)); // child == cap+1, refused
        assert!(child_depth_exceeds(MAX_SUBWORKFLOW_DEPTH + 5));
        // KT-2057 — a trigger context carrying `u64::MAX` neither panics nor wraps to 0.
        assert!(child_depth_exceeds(usize::MAX));
    }

    // ── Phase 3b — foreach helpers ──────────────────────────────────────

    #[test]
    fn parse_foreach_accepts_array_of_objects() {
        let items = parse_foreach_items(r#"[{"id":"a","what":"x"},{"id":"b"}]"#).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], "a");
    }

    #[test]
    fn parse_foreach_rejects_non_array_empty_and_oversized() {
        assert!(
            parse_foreach_items(r#"{"id":"a"}"#).is_err(),
            "object is not a work-list"
        );
        assert!(parse_foreach_items("not json").is_err());
        assert!(parse_foreach_items("[]").unwrap_err().contains("empty"));
        let big = format!("[{}]", vec!["{}"; 31].join(","));
        assert!(parse_foreach_items(&big).unwrap_err().contains("cap"));
    }

    #[test]
    fn aggregate_foreach_maps_outcomes_to_signals() {
        assert_eq!(aggregate_foreach(3, 0), ("OK", "OK"));
        assert_eq!(aggregate_foreach(2, 1), ("PARTIAL", "PARTIAL"));
        assert_eq!(aggregate_foreach(0, 3), ("SUBWF_FAILED", "SUBWF_FAILED"));
    }

    #[test]
    fn current_task_vars_expose_scalars_for_templating() {
        let item = serde_json::json!({
            "id": "pr-42", "number": 42, "draft": false,
            "title": "Fix bug", "labels": ["a", "b"], "meta": null,
        });
        let vars: std::collections::HashMap<_, _> = super::current_task_template_vars(&item)
            .into_iter()
            .collect();
        // scalar fields stringify so `{{current_task.number}}` resolves to "42"
        assert_eq!(vars["current_task.number"], "42");
        assert_eq!(vars["current_task.id"], "pr-42");
        assert_eq!(vars["current_task.title"], "Fix bug");
        assert_eq!(vars["current_task.draft"], "false");
        // null → empty string (no literal "null" leaking into a path)
        assert_eq!(vars["current_task.meta"], "");
        // nested arrays/objects render as compact JSON
        assert_eq!(vars["current_task.labels"], "[\"a\",\"b\"]");
        // the whole item is also available
        assert!(vars["current_task"].contains("\"number\":42"));
    }

    #[test]
    fn current_task_vars_tolerate_a_non_object_item() {
        // a bare-scalar work-list item (e.g. `["EW-1","EW-2"]`) still yields
        // the whole-item var without panicking.
        let vars: std::collections::HashMap<_, _> =
            super::current_task_template_vars(&serde_json::json!("EW-1"))
                .into_iter()
                .collect();
        assert_eq!(vars["current_task"], "\"EW-1\"");
        assert!(!vars.keys().any(|k| k.starts_with("current_task.")));
    }

    // ── Flip économique — tier routing + mechanical files ───────────────

    #[test]
    fn tier_for_complexity_maps_low_high_only() {
        use crate::models::ModelTier;
        assert!(matches!(
            super::tier_for_complexity(Some("low")),
            Some(ModelTier::Economy)
        ));
        assert!(matches!(
            super::tier_for_complexity(Some("high")),
            Some(ModelTier::Reasoning)
        ));
        assert!(super::tier_for_complexity(Some("med")).is_none());
        assert!(super::tier_for_complexity(None).is_none());
    }

    #[test]
    fn mechanical_files_validated_and_guarded() {
        use serde_json::json;
        // happy path: clear mechanical item, no marker required
        let ok = json!({"id":"a","mechanical":true,"files":[{"path":"config/a.yaml","content":"x: 1\n"}]});
        assert_eq!(super::validate_mechanical_files(&ok).unwrap().len(), 1);
        // decided item must embed its marker
        let dec = json!({"id":"a","chosen":"x","files":[{"path":"c.yaml","content":"no marker"}]});
        assert!(super::validate_mechanical_files(&dec)
            .unwrap_err()
            .contains("marker"));
        let dec_ok = json!({"id":"a","chosen":"x","files":[{"path":"c.yaml","content":"# KRONN-ASSUMED(a): x\nv: 1\n"}]});
        assert!(super::validate_mechanical_files(&dec_ok).is_ok());
        // path traversal / absolute / .git rejected
        for bad in ["../evil", "/etc/passwd", ".git/hooks/pre-commit"] {
            let item = json!({"id":"a","files":[{"path": bad, "content":"x"}]});
            assert!(
                super::validate_mechanical_files(&item)
                    .unwrap_err()
                    .contains("rejected"),
                "{bad}"
            );
        }
        // missing files[] → fall back to agent (error string)
        assert!(super::validate_mechanical_files(&json!({"id":"a"})).is_err());
    }

    fn ticket_variable(
        source: Option<crate::models::PromptVariableSource>,
    ) -> crate::models::PromptVariable {
        serde_json::from_value(serde_json::json!({
            "name": "ticket", "label": "Ticket", "placeholder": "",
            "source": source,
            "source_ref": source.as_ref().map(|_| "<env.TICKET>"),
        }))
        .expect("variable")
    }

    /// KT-796: a SubWorkflow hands its child the mapped launch variables,
    /// prepared into the child's snapshot exactly like a manual launch.
    #[tokio::test]
    async fn a_sub_workflow_passes_mapped_variables_to_a_child_that_requires_them() {
        let (state, tokens, agents, _ws, _) = foreach_fixture().await;
        let child: crate::models::Workflow = serde_json::from_value(serde_json::json!({
            "id": "needs-ticket", "name": "needs ticket", "project_id": null,
            "trigger": {"type": "Manual"},
            "steps": [{
                "name": "echo", "step_type": {"type": "TransformData"},
                "transform_data": {"input_from": "{{ticketKey}}", "fields": [{"target": "ticket", "source": "$"}]},
            }],
            "actions": [],
            "safety": {"sandbox": false, "max_files": null, "max_lines": null, "require_approval": false},
            "workspace_config": null, "concurrency_limit": null,
            "variables": [{"name": "ticketKey", "label": "Ticket", "placeholder": ""}],
            "enabled": true,
            "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now(),
        }))
        .unwrap();
        state
            .db
            .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &child))
            .await
            .unwrap();
        let mut ctx = crate::workflows::template::TemplateContext::new();
        // The child's last output must cross the parent boundary whole,
        // including a transition beyond the no-op history cut.
        let ticket = format!("EW-42 {} To Review", "é".repeat(3000));
        ctx.set("ticket", &ticket);
        let parent_variables = vec![ticket_variable(None)];
        let run = |step: crate::models::WorkflowStep,
                   variables: Vec<crate::models::PromptVariable>| {
            let (state, tokens, agents, ctx) =
                (state.clone(), tokens.clone(), agents.clone(), ctx.clone());
            async move {
                super::execute_sub_workflow_step(
                    &state,
                    "parent-run",
                    0,
                    &step,
                    &tokens,
                    &agents,
                    crate::workflows::runner::SharedBudget::root(50),
                    None,
                    super::ChildLaunch {
                        ctx: &ctx,
                        parent_variables: &variables,
                        parent_project_id: None,
                        cancel: None,
                    },
                )
                .await
            }
        };

        let mapped = step_json(serde_json::json!({
            "name": "child", "step_type": {"type": "SubWorkflow"},
            "sub_workflow_id": "needs-ticket",
            "sub_workflow_variables": {"ticketKey": "{{ticket}}"},
        }));
        let outcome = run(mapped.clone(), parent_variables.clone()).await;
        assert_eq!(
            outcome.result.status,
            crate::models::RunStatus::Success,
            "{}",
            outcome.result.output
        );
        let child_id = outcome.result.child_run_id.clone().expect("child run id");
        let key = crate::core::crypto::parse_secret(
            state
                .config
                .read()
                .await
                .encryption_secret
                .as_deref()
                .unwrap(),
        )
        .unwrap();
        let lookup = child_id.clone();
        let (child_run, values) = state
            .db
            .with_conn(move |conn| {
                Ok((
                    crate::db::workflows::get_run(conn, &lookup)?.expect("child row"),
                    crate::db::execution_variable_snapshots::load_values(
                        conn,
                        "workflow",
                        &lookup,
                        &key,
                        chrono::Utc::now(),
                    )?,
                ))
            })
            .await
            .unwrap();
        assert_eq!(
            values,
            Some(std::collections::HashMap::from([(
                "ticketKey".to_string(),
                ticket.clone()
            )]))
        );
        assert!(
            child_run.step_results[0].output.contains("EW-42"),
            "the child renders the variable: {}",
            child_run.step_results[0].output
        );

        let envelope =
            crate::workflows::template::extract_step_envelope(&outcome.result.output).unwrap();
        let data: serde_json::Value = serde_json::from_str(&envelope.data_json).unwrap();
        assert_eq!(data["last_output"], child_run.step_results[0].output);
        assert!(child_run.step_results[0].output.contains(&ticket));
        // Without a mapping the required variable is missing: refused before the child runs.
        let mut unmapped = mapped.clone();
        unmapped.sub_workflow_variables.clear();
        let missing = run(unmapped, parent_variables.clone()).await;
        assert_eq!(missing.result.status, crate::models::RunStatus::Failed);
        assert!(
            missing.result.output.contains("missing_user_input"),
            "{}",
            missing.result.output
        );

        // A name the child does not declare is an error, not a silent drop.
        let mut unknown = mapped.clone();
        unknown
            .sub_workflow_variables
            .insert("ticket_key".into(), "{{ticket}}".into());
        let undeclared = run(unknown, parent_variables).await;
        assert!(
            undeclared
                .result
                .output
                .contains("declares no launch variable `ticket_key`"),
            "{}",
            undeclared.result.output
        );

        // A parent secret is never forwarded.
        let secret = run(
            mapped,
            vec![ticket_variable(Some(
                crate::models::PromptVariableSource::ProjectEnv,
            ))],
        )
        .await;
        assert!(
            secret.result.output.contains("Secrets are not forwarded"),
            "{}",
            secret.result.output
        );
    }

    // ─── KT-1038 — the foreach file stays inside the worktree ───

    #[test]
    fn foreach_file_must_be_a_plain_worktree_relative_path() {
        for ok in ["", "  ", "tasks.json", ".kronn/tasks.json", "a/b/c.json"] {
            assert!(super::validate_foreach_file(ok).is_ok(), "{ok:?}");
        }
        for bad in [
            "/etc/passwd",
            "../tasks.json",
            "a/../../x.json",
            "a\\b.json",
            "a\0b",
        ] {
            assert!(super::validate_foreach_file(bad).is_err(), "{bad:?}");
        }
    }

    #[tokio::test]
    async fn foreach_refuses_a_file_outside_the_worktree() {
        let (state, tokens, agents, ws, step) = foreach_fixture().await;
        let outside = tempfile::TempDir::new().unwrap();
        let secret = outside.path().join("secret.json");
        std::fs::write(&secret, r#"[{"id":"LEAK","what":"x"}]"#).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, ws.path().join("link.json")).unwrap();
        let ctx = crate::workflows::template::TemplateContext::new();
        let mut paths = vec![
            secret.to_string_lossy().into_owned(),
            "../secret.json".into(),
        ];
        if cfg!(unix) {
            paths.push("link.json".into());
        }
        for path in paths {
            let mut escaping = step.clone();
            escaping.sub_workflow_foreach_file = Some(path.clone());
            let outcome = super::execute_sub_workflow_step(
                &state,
                "parent-run",
                0,
                &escaping,
                &tokens,
                &agents,
                crate::workflows::runner::SharedBudget::root(50),
                Some(ws.path().to_string_lossy().to_string()),
                super::ChildLaunch {
                    ctx: &ctx,
                    parent_variables: &[],
                    parent_project_id: None,
                    cancel: None,
                },
            )
            .await;
            assert_eq!(
                outcome.result.status,
                crate::models::RunStatus::Failed,
                "{path}"
            );
            assert!(
                outcome.result.output.contains("worktree")
                    && !outcome.result.output.contains("LEAK"),
                "{path}: {}",
                outcome.result.output
            );
        }
        assert_eq!(child_rows_for(&state, "LEAK").await, 0);
        // The fixture's own relative file still fans out.
        let data = run_foreach(&state, &tokens, &agents, &ws, &step).await;
        assert_eq!(data["items"].as_array().map(Vec::len), Some(2), "{data}");
    }

    #[cfg(unix)] // creates symlinks through std::os::unix
    #[tokio::test]
    async fn foreach_never_writes_through_a_planted_symlink() {
        let (state, tokens, agents, ws, step) = foreach_fixture().await;
        let outside = tempfile::TempDir::new().unwrap();
        let victim = outside.path().join("victim.txt");
        std::fs::write(&victim, b"keep").unwrap();
        std::os::unix::fs::symlink(&victim, ws.path().join(".kronn/current_task.json")).unwrap();
        let ctx = crate::workflows::template::TemplateContext::new();
        let outcome = super::execute_sub_workflow_step(
            &state,
            "parent-run",
            0,
            &step,
            &tokens,
            &agents,
            crate::workflows::runner::SharedBudget::root(50),
            Some(ws.path().to_string_lossy().to_string()),
            super::ChildLaunch {
                ctx: &ctx,
                parent_variables: &[],
                parent_project_id: None,
                cancel: None,
            },
        )
        .await;
        assert_eq!(
            std::fs::read(&victim).unwrap(),
            b"keep",
            "the outside file is untouched"
        );
        // The link is replaced, not written through, so the items still run.
        assert_eq!(
            outcome.result.status,
            crate::models::RunStatus::Success,
            "{}",
            outcome.result.output
        );
    }

    // ─── KT-1045 — a child goes through its workflow's admission ───
    /// A budget bounded like a runner whose timeout guard of `seconds`
    /// started now: the foreach waits for capacity until just before it.
    /// A run with `left` seconds of its `seconds` budget remaining.
    fn budget_with_left(left: i64, seconds: u64) -> crate::workflows::runner::SharedBudget {
        crate::workflows::runner::SharedBudget::root(50).within_deadline(
            chrono::Utc::now() + chrono::Duration::seconds(left),
            seconds,
        )
    }

    fn budget_with_timeout(seconds: u64) -> crate::workflows::runner::SharedBudget {
        crate::workflows::runner::SharedBudget::root(50).within_deadline(
            chrono::Utc::now() + chrono::Duration::seconds(seconds as i64),
            seconds,
        )
    }

    async fn finish_run_later(state: &crate::AppState, run_id: &'static str, after_ms: u64) {
        let state = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(after_ms)).await;
            state
                .db
                .with_conn(move |c| {
                    c.execute(
                        "UPDATE workflow_runs SET status = 'Success', finished_at = datetime('now') WHERE id = ?1",
                        [run_id],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
        });
    }

    #[tokio::test]
    async fn a_child_over_its_concurrency_limit_is_not_started() {
        let (state, tokens, agents, ws, foreach_step) = foreach_fixture().await;
        let child = state
            .db
            .with_conn(|c| crate::db::workflows::get_workflow(c, "child-wf"))
            .await
            .unwrap()
            .unwrap();
        let mut limited = child.clone();
        limited.concurrency_limit = Some(1);
        let mut active = state
            .db
            .with_conn(|c| crate::db::workflows::get_run(c, "parent-run"))
            .await
            .unwrap()
            .unwrap();
        active.id = "child-already-running".into();
        active.workflow_id = "child-wf".into();
        state
            .db
            .with_conn(move |c| {
                crate::db::workflows::update_workflow(c, &limited)?;
                crate::db::workflows::insert_run(c, &active)
            })
            .await
            .unwrap();
        let children = |state: crate::AppState| async move {
            state
                .db
                .with_conn(|c| {
                    Ok(c.query_row(
                        "SELECT COUNT(*) FROM workflow_runs WHERE parent_run_id = 'parent-run'",
                        [],
                        |r| r.get::<_, i64>(0),
                    )?)
                })
                .await
                .unwrap()
        };
        let ctx = crate::workflows::template::TemplateContext::new();
        let launch = || super::ChildLaunch {
            ctx: &ctx,
            parent_variables: &[],
            parent_project_id: None,
            cancel: None,
        };
        let single = step_json(serde_json::json!({
            "name": "child", "step_type": {"type": "SubWorkflow"},
            "sub_workflow_id": "child-wf",
        }));

        let refused = super::execute_sub_workflow_step(
            &state,
            "parent-run",
            0,
            &single,
            &tokens,
            &agents,
            crate::workflows::runner::SharedBudget::root(50),
            None,
            launch(),
        )
        .await;
        assert_eq!(refused.result.status, crate::models::RunStatus::Failed);
        assert!(
            refused
                .result
                .output
                .contains("not started: Concurrency limit reached (1/1)"),
            "{}",
            refused.result.output
        );
        assert_eq!(
            children(state.clone()).await,
            0,
            "no child row was inserted"
        );

        // The wait for capacity ends just before the runner's timeout. A 60 s
        // run with 8 s left: its 6 s margin keeps the wait short and leaves
        // a loaded machine time to record the skips before the deadline.
        let foreach = super::execute_sub_workflow_step(
            &state,
            "parent-run",
            0,
            &foreach_step,
            &tokens,
            &agents,
            crate::workflows::runner::SharedBudget::root(50)
                .within_deadline(chrono::Utc::now() + chrono::Duration::seconds(8), 60),
            Some(ws.path().to_string_lossy().to_string()),
            launch(),
        )
        .await;
        assert_ne!(foreach.result.status, crate::models::RunStatus::Success);
        let data =
            crate::workflows::step_output_format::parse_envelope_for_test(&foreach.result.output)
                ["data"]
                .clone();
        let statuses: Vec<_> = data["items"]
            .as_array()
            .map(|items| items.iter().map(|i| i["status"].clone()).collect())
            .unwrap_or_default();
        assert!(
            !statuses.is_empty() && statuses.iter().all(|s| s == "SkippedConcurrencyLimit"),
            "{}",
            foreach.result.output
        );
        assert_eq!(data["skipped_concurrency_limit"], 2);
        assert!(
            foreach.result.output.contains("SKIPPED"),
            "{}",
            foreach.result.output
        );
        assert!(
            data["items"][0]["error"]
                .as_str()
                .unwrap_or_default()
                .contains("Waited"),
            "{data}"
        );
        assert_eq!(children(state.clone()).await, 0);

        // Once the other run has finished, the child is admitted.
        state
            .db
            .with_conn(|c| {
                c.execute(
                    "UPDATE workflow_runs SET status = 'Success' WHERE id = 'child-already-running'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let admitted = super::execute_sub_workflow_step(
            &state,
            "parent-run",
            0,
            &single,
            &tokens,
            &agents,
            crate::workflows::runner::SharedBudget::root(50),
            None,
            launch(),
        )
        .await;
        assert_eq!(
            admitted.result.status,
            crate::models::RunStatus::Success,
            "{}",
            admitted.result.output
        );
    }

    #[tokio::test]
    async fn a_foreach_item_waits_for_capacity_then_runs() {
        let (state, tokens, agents, ws, step) = foreach_fixture().await;
        let mut active = state
            .db
            .with_conn(|c| crate::db::workflows::get_run(c, "parent-run"))
            .await
            .unwrap()
            .unwrap();
        active.id = "holder".into();
        active.workflow_id = "child-wf".into();
        state
            .db
            .with_conn(move |c| {
                let mut child = crate::db::workflows::get_workflow(c, "child-wf")?.unwrap();
                child.concurrency_limit = Some(1);
                crate::db::workflows::update_workflow(c, &child)?;
                crate::db::workflows::insert_run(c, &active)
            })
            .await
            .unwrap();
        finish_run_later(&state, "holder", 300).await;
        let started = std::time::Instant::now();
        let data = run_foreach(&state, &tokens, &agents, &ws, &step).await;
        assert!(started.elapsed() >= std::time::Duration::from_millis(250));
        let items = data["items"].as_array().unwrap();
        assert!(
            items.iter().all(|item| item["status"] == "Success"),
            "{data}"
        );
        assert_eq!(data["skipped_concurrency_limit"], 0);
    }

    /// A top-level run "outer-run" of parent-wf whose only step fans out
    /// over child-wf, the child's single slot being held by "holder".
    async fn outer_foreach_run(
        state: &crate::AppState,
        step: &crate::models::WorkflowStep,
        timeout_seconds: u64,
        ws: &tempfile::TempDir,
    ) -> (crate::models::Workflow, crate::models::WorkflowRun) {
        let step = step.clone();
        // No project: the run keeps this path as the worktree its steps use.
        let ws = ws.path().to_string_lossy().to_string();
        state
            .db
            .with_conn(move |c| {
                let mut child = crate::db::workflows::get_workflow(c, "child-wf")?.unwrap();
                child.concurrency_limit = Some(1);
                crate::db::workflows::update_workflow(c, &child)?;
                let mut parent = crate::db::workflows::get_workflow(c, "parent-wf")?.unwrap();
                parent.steps = vec![step];
                parent.guards = Some(crate::models::WorkflowGuards {
                    timeout_seconds: Some(timeout_seconds),
                    ..Default::default()
                });
                crate::db::workflows::update_workflow(c, &parent)?;
                let mut holder = crate::db::workflows::get_run(c, "parent-run")?.unwrap();
                holder.id = "holder".into();
                holder.workflow_id = "child-wf".into();
                crate::db::workflows::insert_run(c, &holder)?;
                let mut outer = holder.clone();
                outer.id = "outer-run".into();
                outer.workflow_id = "parent-wf".into();
                outer.status = crate::models::RunStatus::Pending;
                outer.started_at = chrono::Utc::now();
                outer.workspace_path = Some(ws);
                crate::db::workflows::insert_run(c, &outer)?;
                Ok((parent, outer))
            })
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn the_runner_records_skipped_items_before_its_timeout() {
        let (state, tokens, agents, ws, step) = foreach_fixture().await;
        let (parent, mut outer) = outer_foreach_run(&state, &step, 100, &ws).await;
        // 89 of 100 s spent: the capacity wait (10 s margin) ends in about 1 s, and
        // the runner's deadline leaves 10 s to record the skipped items.
        outer.started_at = chrono::Utc::now() - chrono::Duration::seconds(89);
        // A stored edit of the guard must not move the running deadline: a run
        // that read it would wait past its deadline instead of recording the skips.
        state
            .db
            .with_conn(|c| {
                let mut parent = crate::db::workflows::get_workflow(c, "parent-wf")?.unwrap();
                parent.guards = Some(crate::models::WorkflowGuards {
                    timeout_seconds: Some(3600),
                    ..Default::default()
                });
                crate::db::workflows::update_workflow(c, &parent)?;
                Ok(())
            })
            .await
            .unwrap();
        let _ = crate::workflows::runner::execute_run(
            state.clone(),
            &parent,
            &mut outer,
            &tokens,
            &agents,
            None,
            None,
            None,
        )
        .await;
        let stored = state
            .db
            .with_conn(|c| crate::db::workflows::get_run(c, "outer-run"))
            .await
            .unwrap()
            .unwrap();
        let fanout = stored
            .step_results
            .iter()
            .find(|r| r.step_name == "fanout")
            .expect("the foreach step result is persisted");
        assert!(fanout.output.contains("SKIPPED"), "{}", fanout.output);
        assert!(
            fanout.output.contains("SkippedConcurrencyLimit"),
            "{}",
            fanout.output
        );
        assert_ne!(fanout.status, crate::models::RunStatus::StoppedByGuard);
    }

    #[tokio::test]
    async fn cancelling_the_run_ends_a_capacity_wait_without_starting_the_child() {
        let (state, tokens, agents, ws, step) = foreach_fixture().await;
        let (parent, mut outer) = outer_foreach_run(&state, &step, 3600, &ws).await;
        let canceller = {
            let state = state.clone();
            async move {
                for _ in 0..200 {
                    if state
                        .cancel_registry
                        .lock()
                        .unwrap()
                        .contains_key("outer-run")
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                }
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                crate::workflows::cancellation::cancel_run_tree(
                    &state,
                    "outer-run",
                    crate::workflows::cancellation::CancellationScope::RunTree,
                    "cancelled_by_operator",
                )
                .await
                .unwrap();
            }
        };
        let started = std::time::Instant::now();
        let run = crate::workflows::runner::execute_run(
            state.clone(),
            &parent,
            &mut outer,
            &tokens,
            &agents,
            None,
            None,
            None,
        );
        let (_, ()) = tokio::join!(run, canceller);
        assert!(started.elapsed() < std::time::Duration::from_secs(30));
        assert_eq!(outer.status, crate::models::RunStatus::Cancelled);
        let children = state
            .db
            .with_conn(|c| crate::db::workflows::subworkflow_children(c, "outer-run"))
            .await
            .unwrap();
        assert!(children.is_empty(), "no child started after the cancel");
    }

    #[tokio::test]
    async fn no_pending_child_survives_a_settled_cancellation() {
        let (state, _, _, _ws, _) = foreach_fixture().await;
        let (child_wf, parent) = state
            .db
            .with_conn(|c| {
                Ok((
                    crate::db::workflows::get_workflow(c, "child-wf")?.unwrap(),
                    crate::db::workflows::get_run(c, "parent-run")?.unwrap(),
                ))
            })
            .await
            .unwrap();
        let child = |id: &str| {
            let mut run = parent.clone();
            run.id = id.into();
            run.workflow_id = "child-wf".into();
            run.parent_run_id = Some("parent-run".into());
            run.run_type = "subworkflow".into();
            run.status = crate::models::RunStatus::Pending;
            run
        };
        let admit = |run: crate::models::WorkflowRun| {
            let (state, wf) = (state.clone(), child_wf.clone());
            async move {
                state
                    .db
                    .with_conn(move |c| {
                        crate::workflows::concurrency::insert_child_within_limit(c, &wf, &run, None)
                    })
                    .await
            }
        };

        // A blocked connection queues an admission and the cancellation;
        // whichever runs first, no child is left Pending or Running.
        let blocker = state.db.with_conn(|_| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            Ok(())
        });
        let cancel = crate::workflows::cancellation::cancel_run_tree(
            &state,
            "parent-run",
            crate::workflows::cancellation::CancellationScope::RunTree,
            "cancelled_by_operator",
        );
        let (blocked, _admitted, cancelled) = tokio::join!(blocker, admit(child("racing")), cancel);
        blocked.unwrap();
        cancelled.unwrap();
        let live: i64 = state
            .db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM workflow_runs
                      WHERE parent_run_id = 'parent-run' AND status IN ('Pending', 'Running')",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(live, 0);

        // Once settled, an admission is refused and inserts nothing.
        let late = admit(child("late")).await;
        assert!(
            late.as_ref()
                .is_err_and(|e| e.to_string().contains("is Cancelled")),
            "{late:?}"
        );
        let found = state
            .db
            .with_conn(|c| crate::db::workflows::get_run(c, "late"))
            .await
            .unwrap();
        assert!(found.is_none());
    }

    #[tokio::test]
    async fn an_admission_queued_across_the_timeout_inserts_nothing() {
        let (state, _, _, _ws, _) = foreach_fixture().await;
        let (child_wf, mut child) = state
            .db
            .with_conn(|c| {
                Ok((
                    crate::db::workflows::get_workflow(c, "child-wf")?.unwrap(),
                    crate::db::workflows::get_run(c, "parent-run")?.unwrap(),
                ))
            })
            .await
            .unwrap();
        child.id = "late-child".into();
        child.workflow_id = "child-wf".into();
        child.parent_run_id = Some("parent-run".into());
        child.run_type = "subworkflow".into();
        child.status = crate::models::RunStatus::Pending;
        // The parent row still says Running, but its runner's deadline passes
        // while the admission waits behind a blocked connection.
        let deadline = chrono::Utc::now() + chrono::Duration::milliseconds(100);
        let blocker = state.db.with_conn(|_| {
            std::thread::sleep(std::time::Duration::from_millis(300));
            Ok(())
        });
        let admission = {
            let state = state.clone();
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                state
                    .db
                    .with_conn(move |c| {
                        crate::workflows::concurrency::insert_child_within_limit(
                            c,
                            &child_wf,
                            &child,
                            Some(deadline),
                        )
                    })
                    .await
            }
        };
        let (blocked, admitted) = tokio::join!(blocker, admission);
        blocked.unwrap();
        assert!(
            admitted
                .as_ref()
                .is_err_and(|e| e.to_string().contains("timeout passed")),
            "{admitted:?}"
        );
        let found = state
            .db
            .with_conn(|c| crate::db::workflows::get_run(c, "late-child"))
            .await
            .unwrap();
        assert!(found.is_none(), "no orphan Pending child");
    }

    #[tokio::test]
    async fn a_timed_out_step_settles_the_children_it_left_behind() {
        let (state, tokens, agents, ws, _) = foreach_fixture().await;
        // An Exec step that outlives the guard stands in for any step kind.
        let mut sleep = step_json(serde_json::json!({
            "name": "slow", "step_type": {"type": "Exec"},
            "exec_command": "sleep", "exec_args": ["5"],
        }));
        sleep.exec_timeout_secs = Some(30);
        let (mut parent, mut outer) = outer_foreach_run(&state, &sleep, 1, &ws).await;
        // Exec needs a project directory; the run uses its main tree.
        let now = chrono::Utc::now().to_rfc3339();
        let project: crate::models::Project = serde_json::from_value(serde_json::json!({
            "id": "timeout-project", "name": "timeout", "path": ws.path().to_string_lossy(),
            "repo_url": null, "token_override": null,
            "ai_config": {"detected": false, "configs": []},
            "created_at": now, "updated_at": now,
        }))
        .unwrap();
        parent.exec_allowlist = vec!["sleep".into()];
        parent.project_id = Some("timeout-project".into());
        outer.workspace_path = None;
        let (saved_parent, saved_outer) = (parent.clone(), outer.clone());
        state
            .db
            .with_conn(move |c| {
                crate::db::projects::insert_project(c, &project)?;
                crate::db::workflows::update_workflow(c, &saved_parent)?;
                c.execute(
                    "UPDATE workflow_runs SET workspace_path = NULL WHERE id = ?1",
                    [&saved_outer.id],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let orphan = {
            let mut run = outer.clone();
            run.id = "orphan-child".into();
            run.workflow_id = "child-wf".into();
            run.parent_run_id = Some("outer-run".into());
            run.run_type = "subworkflow".into();
            run.workspace_path = None;
            run
        };
        // A → B → C: the grandchild must not survive A's timeout either.
        let grandchild = {
            let mut run = orphan.clone();
            run.id = "orphan-grandchild".into();
            run.parent_run_id = Some("orphan-child".into());
            run.status = crate::models::RunStatus::Running;
            run
        };
        state
            .db
            .with_conn(move |c| {
                crate::db::workflows::insert_run(c, &orphan)?;
                crate::db::workflows::insert_run(c, &grandchild)
            })
            .await
            .unwrap();
        let _ = crate::workflows::runner::execute_run(
            state.clone(),
            &parent,
            &mut outer,
            &tokens,
            &agents,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(
            outer.status,
            crate::models::RunStatus::StoppedByGuard,
            "{:?}",
            outer.step_results
        );
        let live: i64 = state
            .db
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT COUNT(*) FROM workflow_runs
                      WHERE id IN ('orphan-child', 'orphan-grandchild')
                        AND status IN ('Pending', 'Running')",
                    [],
                    |r| r.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(live, 0, "no Running or Pending descendant is left");
    }

    #[tokio::test]
    async fn a_between_step_guard_stop_settles_a_fire_and_forget_batch() {
        let (state, tokens, agents, ws, _) = foreach_fixture().await;
        // A step that loops onto itself trips loop detection between steps.
        let looping = step_json(serde_json::json!({
            "name": "loop", "step_type": {"type": "JsonData"},
            "json_data_payload": {"again": true},
            "on_result": [{"contains": "OK", "action": {"type": "Goto", "step_name": "loop"}}],
        }));
        let (mut parent, mut outer) = outer_foreach_run(&state, &looping, 3600, &ws).await;
        parent.guards = Some(crate::models::WorkflowGuards {
            loop_detection_max_revisits: Some(1),
            ..Default::default()
        });
        let saved = parent.clone();
        state
            .db
            .with_conn(move |c| {
                crate::db::workflows::update_workflow(c, &saved)?;
                // A batch child left running by an earlier fire-and-forget
                // step, with a queued agent dispatch.
                let now = chrono::Utc::now().to_rfc3339();
                c.execute(
                    "INSERT INTO workflow_runs
                     (id, workflow_id, status, run_type, parent_run_id,
                      step_results_json, started_at, batch_total)
                     VALUES ('batch-child', 'child-wf', 'Running', 'batch', 'outer-run',
                      '[]', ?1, 1)",
                    [&now],
                )?;
                c.execute(
                    "INSERT INTO discussions
                     (id, title, agent, participants_json, workflow_run_id,
                      awaiting_agent, created_at, updated_at, message_count, next_message_seq)
                     VALUES ('batch-disc', 'item', 'ClaudeCode', '[\"ClaudeCode\"]',
                      'batch-child', 1, ?1, ?1, 1, 1)",
                    [&now],
                )?;
                c.execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, channel, content, timestamp, sort_order)
                     VALUES ('batch-msg', 'batch-disc', 'User', 'main', 'work', ?1, 0)",
                    [&now],
                )?;
                crate::db::agent_dispatch::enqueue(
                    c,
                    crate::db::agent_dispatch::NewAgentDispatchJob {
                        id: "batch-job",
                        discussion_id: "batch-disc",
                        trigger_message_id: "batch-msg",
                        trigger_sort_order: 0,
                        dedupe_key: "batch-job",
                        agent_override: None,
                        chain_prompt_ids: &[],
                        batch_item: None,
                        group_id: Some("batch-child"),
                        group_concurrency_limit: Some(1),
                    },
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let _ = crate::workflows::runner::execute_run(
            state.clone(),
            &parent,
            &mut outer,
            &tokens,
            &agents,
            None,
            None,
            None,
        )
        .await;
        assert_eq!(
            outer.status,
            crate::models::RunStatus::StoppedByGuard,
            "{:?}",
            outer.step_results
        );
        let (batch, job): (String, String) = state
            .db
            .with_conn(|c| {
                Ok((
                    c.query_row(
                        "SELECT status FROM workflow_runs WHERE id = 'batch-child'",
                        [],
                        |r| r.get(0),
                    )?,
                    c.query_row(
                        "SELECT status FROM agent_dispatch_jobs WHERE id = 'batch-job'",
                        [],
                        |r| r.get(0),
                    )?,
                ))
            })
            .await
            .unwrap();
        assert_eq!((batch.as_str(), job.as_str()), ("Cancelled", "Cancelled"));
    }

    #[tokio::test]
    async fn the_retained_token_ends_a_capacity_wait() {
        // Cancellation removes the registry entry first: only the token the
        // runner kept can tell the wait to stop.
        let token = tokio_util::sync::CancellationToken::new();
        let far = chrono::Utc::now() + chrono::Duration::hours(1);
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let refuse = || {
            attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            async { Ok(Err("Concurrency limit reached (1/1)".to_string())) }
        };
        let canceller = async {
            tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            token.cancel();
        };
        let (waited, ()) = tokio::join!(
            super::wait_for_capacity(Some(&token), far, refuse),
            canceller
        );
        assert!(waited.unwrap().is_err());
        assert!(attempts.load(std::sync::atomic::Ordering::Relaxed) >= 2);
    }

    #[tokio::test]
    async fn a_pre_upgrade_child_resumes_under_its_rendered_key() {
        let (state, tokens, agents, ws, _) = foreach_fixture().await;
        std::fs::write(ws.path().join("tasks.json"), r#"[{"id":"T1"}]"#).unwrap();
        let keyed: crate::models::Workflow = serde_json::from_value(serde_json::json!({
            "id": "keyed", "name": "keyed", "project_id": null,
            "trigger": {"type": "Manual"},
            "steps": [{"name": "noop", "step_type": {"type": "JsonData"}, "json_data_payload": {"ok": true}}],
            "actions": [], "safety": {}, "workspace_config": null,
            "concurrency_limit": 1, "concurrency_key": "{{ticketKey}}",
            "variables": [{"name": "ticketKey", "label": "Ticket", "placeholder": ""}],
            "enabled": true,
            "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now(),
        }))
        .unwrap();
        state
            .db
            .with_conn(move |c| {
                crate::db::workflows::insert_workflow(c, &keyed)?;
                // Interrupted by an older version: no key stored.
                c.execute(
                    "INSERT INTO workflow_runs
                     (id, workflow_id, status, run_type, parent_run_id, concurrency_key,
                      trigger_context, step_results_json, started_at, finished_at)
                     VALUES ('old-child', 'keyed', 'Interrupted', 'subworkflow', 'parent-run', NULL,
                      '{\"__subwf_item__\":0,\"__subwf_item_id__\":\"T1\"}', '[]',
                      datetime('now'), datetime('now'))",
                    [],
                )?;
                c.execute(
                    "INSERT INTO workflow_runs
                     (id, workflow_id, status, run_type, concurrency_key,
                      trigger_context, step_results_json, started_at)
                     VALUES ('t1-holder', 'keyed', 'Running', 'linear', 'T1', NULL, '[]', datetime('now'))",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let step = step_json(serde_json::json!({
            "name": "fanout", "step_type": {"type": "SubWorkflow"},
            "sub_workflow_id": "keyed",
            "sub_workflow_foreach_file": "tasks.json",
            "sub_workflow_variables": {"ticketKey": "{{current_task.id}}"},
        }));
        let run = |state: crate::AppState, budget: crate::workflows::runner::SharedBudget| {
            let (tokens, agents, ws, step) = (
                tokens.clone(),
                agents.clone(),
                ws.path().to_path_buf(),
                step.clone(),
            );
            async move {
                let ctx = crate::workflows::template::TemplateContext::new();
                super::execute_sub_workflow_step(
                    &state,
                    "parent-run",
                    0,
                    &step,
                    &tokens,
                    &agents,
                    budget,
                    Some(ws.to_string_lossy().to_string()),
                    super::ChildLaunch {
                        ctx: &ctx,
                        parent_variables: &[],
                        parent_project_id: None,
                        cancel: None,
                    },
                )
                .await
            }
        };
        let stored = |state: crate::AppState| async move {
            state
                .db
                .with_conn(|c| crate::db::workflows::get_run(c, "old-child"))
                .await
                .unwrap()
                .unwrap()
        };

        // The rendered key T1 is held: the old child does not slip through.
        // Capacity wait already over (60 s margin of a 600 s budget, 30 s left), yet
        // the deadline itself is 30 s away: setup under load cannot expire it.
        let refused = run(state.clone(), budget_with_left(30, 600)).await;
        assert!(
            refused.result.output.contains("SkippedConcurrencyLimit"),
            "{}",
            refused.result.output
        );
        assert_eq!(
            stored(state.clone()).await.status,
            crate::models::RunStatus::Interrupted
        );

        // Once T1 is free, it resumes and keeps the rendered key.
        finish_run_later(&state, "t1-holder", 0).await;
        let resumed = run(state.clone(), budget_with_timeout(3600)).await;
        assert!(
            resumed.result.output.contains("\"old-child\""),
            "{}",
            resumed.result.output
        );
        let child = stored(state.clone()).await;
        assert_eq!(child.status, crate::models::RunStatus::Success);
        assert_eq!(child.concurrency_key.as_deref(), Some("T1"));
    }

    #[tokio::test]
    async fn a_keyed_child_is_counted_under_its_rendered_key() {
        let (state, tokens, agents, _ws, _) = foreach_fixture().await;
        let child: crate::models::Workflow = serde_json::from_value(serde_json::json!({
            "id": "keyed", "name": "keyed", "project_id": null,
            "trigger": {"type": "Manual"},
            "steps": [{"name": "noop", "step_type": {"type": "JsonData"}, "json_data_payload": {"ok": true}}],
            "actions": [], "safety": {}, "workspace_config": null,
            "concurrency_limit": 1, "concurrency_key": "{{ticketKey}}",
            "variables": [{"name": "ticketKey", "label": "Ticket", "placeholder": ""}],
            "enabled": true,
            "created_at": chrono::Utc::now(), "updated_at": chrono::Utc::now(),
        }))
        .unwrap();
        let mut active = state
            .db
            .with_conn(|c| crate::db::workflows::get_run(c, "parent-run"))
            .await
            .unwrap()
            .unwrap();
        active.id = "keyed-running".into();
        active.workflow_id = "keyed".into();
        active.concurrency_key = Some("EW-1".into());
        state
            .db
            .with_conn(move |c| {
                crate::db::workflows::insert_workflow(c, &child)?;
                crate::db::workflows::insert_run(c, &active)
            })
            .await
            .unwrap();
        let parent_variables = vec![ticket_variable(None)];
        let launch_for = |ticket: &str| {
            let mut ctx = crate::workflows::template::TemplateContext::new();
            ctx.set("ticket", ticket);
            ctx
        };
        let step = step_json(serde_json::json!({
            "name": "child", "step_type": {"type": "SubWorkflow"},
            "sub_workflow_id": "keyed",
            "sub_workflow_variables": {"ticketKey": "{{ticket}}"},
        }));
        for (ticket, admitted) in [("EW-1", false), ("EW-2", true)] {
            let ctx = launch_for(ticket);
            let outcome = super::execute_sub_workflow_step(
                &state,
                "parent-run",
                0,
                &step,
                &tokens,
                &agents,
                crate::workflows::runner::SharedBudget::root(50),
                None,
                super::ChildLaunch {
                    ctx: &ctx,
                    parent_variables: &parent_variables,
                    parent_project_id: None,
                    cancel: None,
                },
            )
            .await;
            assert_eq!(
                outcome.result.status == crate::models::RunStatus::Success,
                admitted,
                "{ticket}: {}",
                outcome.result.output
            );
        }
    }

    // ─── KT-1018 — a child edited later is checked against its parents ───

    fn workflow_json(id: &str, steps: serde_json::Value) -> crate::models::Workflow {
        serde_json::from_value(serde_json::json!({
            "id": id, "name": id, "project_id": null,
            "trigger": {"type": "Manual"}, "steps": steps, "actions": [],
            "safety": {}, "workspace_config": null, "concurrency_limit": null,
            "enabled": true,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap()
    }

    fn gate_steps() -> serde_json::Value {
        serde_json::json!([
            {"name": "work", "step_type": {"type": "JsonData"}, "json_data_payload": {"ok": true}},
            {"name": "review", "step_type": {"type": "Gate"}, "gate_message": "Go?"}
        ])
    }

    #[test]
    fn a_gate_added_to_a_child_is_refused_through_every_parent() {
        let parent = workflow_json(
            "wf-parent",
            serde_json::json!([{"name": "call", "step_type": {"type": "SubWorkflow"}, "sub_workflow_id": "wf-middle"}]),
        );
        let middle = workflow_json(
            "wf-middle",
            serde_json::json!([{"name": "call", "step_type": {"type": "SubWorkflow"}, "sub_workflow_id": "wf-leaf"}]),
        );
        let leaf = workflow_json(
            "wf-leaf",
            serde_json::json!([{"name": "work", "step_type": {"type": "JsonData"}, "json_data_payload": {}}]),
        );
        let unrelated = workflow_json("wf-unrelated", serde_json::json!([]));
        let all = vec![parent, middle, leaf.clone(), unrelated];
        let with_gate = workflow_json("wf-leaf", gate_steps()).steps;

        let error =
            crate::api::workflows::validate_sub_workflow_parents("wf-leaf", &with_gate, &all)
                .unwrap_err();
        assert!(error.contains("Gate"), "{error}");
        assert!(
            crate::api::workflows::validate_sub_workflow_parents("wf-leaf", &leaf.steps, &all)
                .is_ok()
        );
        assert!(
            crate::api::workflows::validate_sub_workflow_parents("wf-unrelated", &with_gate, &all)
                .is_ok(),
            "a workflow nobody calls may hold a gate"
        );
    }

    #[tokio::test]
    async fn editing_a_child_to_add_a_gate_is_refused_by_the_update_endpoint() {
        let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
        let config = std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        ));
        let state = crate::AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
        let parent = workflow_json(
            "wf-edit-parent",
            serde_json::json!([{"name": "call", "step_type": {"type": "SubWorkflow"}, "sub_workflow_id": "wf-edit-child"}]),
        );
        let child = workflow_json(
            "wf-edit-child",
            serde_json::json!([{"name": "work", "step_type": {"type": "JsonData"}, "json_data_payload": {}}]),
        );
        state
            .db
            .with_conn(move |conn| {
                crate::db::workflows::insert_workflow(conn, &child)?;
                crate::db::workflows::insert_workflow(conn, &parent)
            })
            .await
            .unwrap();
        let request: crate::models::UpdateWorkflowRequest =
            serde_json::from_value(serde_json::json!({ "steps": gate_steps() })).unwrap();

        let response = crate::api::workflows::update_as(
            state.clone(),
            "wf-edit-child".to_string(),
            request,
            crate::api::workflows::WorkflowWriter::Human,
        )
        .await;

        let error = response.0.error.expect("refused");
        assert!(error.contains("wf-edit-parent"), "{error}");
        let stored = state
            .db
            .with_conn(|conn| crate::db::workflows::get_workflow(conn, "wf-edit-child"))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stored.steps.len(), 1, "the edit was not saved");
    }

    /// KT-2212 (round 7, D1): an agent line taking a slug disables every
    /// workflow that `workflow_can_run_in` its project. A child runs where
    /// `child_project_id` puts it, so the two must agree: wherever a parent
    /// runs a child, the child "can run" there.
    #[test]
    fn a_child_runs_only_where_the_slug_rule_says_it_can() {
        let workflow = |home: Option<&str>, scope: serde_json::Value| -> crate::models::Workflow {
            serde_json::from_value(serde_json::json!({
                "id": "child", "name": "child", "project_id": home,
                "project_scope": scope,
                "trigger": {"type": "Manual"}, "steps": [], "actions": [],
                "safety": {"sandbox": false, "max_files": null, "max_lines": null, "require_approval": false},
                "workspace_config": null, "concurrency_limit": null, "enabled": true,
                "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
            }))
            .unwrap()
        };
        let scopes = [
            serde_json::Value::Null,
            serde_json::json!({"type": "All"}),
            serde_json::json!({"type": "Projects", "project_ids": ["b"]}),
            serde_json::json!({"type": "Projects", "project_ids": ["a"]}),
        ];
        for home in [None, Some("a"), Some("b")] {
            for scope in &scopes {
                let child = workflow(home, scope.clone());
                for parent in ["a", "b", "c"] {
                    let runs_in = super::child_project_id(&child, Some(parent)).unwrap();
                    assert!(
                        crate::core::resource_refs::workflow_can_run_in(&child, &runs_in),
                        "home {home:?}, scope {scope}, parent {parent}: runs in {runs_in}"
                    );
                }
            }
        }
        // The round-6 hole: no home, scoped to B, called from a parent in A.
        let homeless_b = workflow(None, scopes[2].clone());
        assert_eq!(
            super::child_project_id(&homeless_b, Some("a")).as_deref(),
            Some("a")
        );
        assert!(crate::core::resource_refs::workflow_can_run_in(
            &homeless_b,
            "a"
        ));
    }
}
