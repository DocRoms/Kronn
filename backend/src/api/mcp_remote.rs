//! 0.8.6 phase 4 — MCP remote control routes.
//!
//! Wraps the existing UI-facing endpoints (`POST /trigger`, `GET /runs/:id`,
//! `POST /quick-prompts/:id/batch`) with two differences :
//!
//! 1. **JSON instead of SSE** — MCP wrappers can't easily consume SSE
//!    streams. These routes do the same work but return a sync JSON
//!    body containing the `run_id` / `disc_id` + the smart-polling hint.
//!
//! 2. **`next_check` smart-polling hint** — every response carries a
//!    `next_check: {wait_seconds, reason, confidence}` so a mobile agent
//!    knows when to call back without burning tokens on tight polling.
//!    Computed via [`crate::core::run_eta`] from historical averages
//!    (`workflow_runs.total_duration_ms` / `qp_versions.
//!    avg_first_agent_duration_ms`).
//!
//! ## Use case
//! Claude Code mobile linked to a PC session → MCP `kronn-internal` →
//! these endpoints. Lets an agent launch a workflow / QP from a phone
//! and track progress without opening the desktop UI.
//!
//! ## Why not SSE
//! On mobile the round-trip per SSE event is wasted tokens — the agent
//! only acts at status transitions, not on every chunk. JSON polling
//! with `next_check` matches the agent's reasoning cadence.

use axum::{
    extract::{Path, State},
    Json,
};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

use crate::core::run_eta::{next_check_initial, next_check_polling, NextCheck};
use crate::models::*;
use crate::AppState;

// ─── Helpers ────────────────────────────────────────────────────────────

/// Average `total_duration_ms` over the last `LIMIT` completed (status
/// = Success | Partial | Failed | Cancelled | StoppedByGuard) runs of a workflow.
/// Returns `(avg_ms, sample_count)` ; sample_count of 0 means no history.
///
/// Used by the smart-polling hint — only `finished_at - started_at` for
/// terminal runs counts ; pending/running ones are excluded so a long
/// in-flight run can't poison the average.
const RUN_AVG_LIMIT: u32 = 10;

fn avg_workflow_duration_ms(runs: &[WorkflowRun]) -> (Option<u64>, u32) {
    let completed: Vec<u64> = runs
        .iter()
        .filter(|r| {
            // Interrupted is terminal but deliberately NOT a duration sample:
            // its finished_at is stamped by the boot reconcile, so "duration"
            // would be the crash-to-reboot gap (a laptop closed overnight =
            // one 10h sample among ten 5min ones → next_check hours late).
            matches!(
                r.status,
                RunStatus::Success
                    | RunStatus::Partial
                    | RunStatus::Failed
                    | RunStatus::Cancelled
                    | RunStatus::StoppedByGuard
            )
        })
        .filter_map(|r| {
            r.finished_at
                .map(|fin| (fin - r.started_at).num_milliseconds().max(0) as u64)
        })
        .take(RUN_AVG_LIMIT as usize)
        .collect();
    let samples = completed.len() as u32;
    if samples == 0 {
        return (None, 0);
    }
    let total: u64 = completed.iter().sum();
    (Some(total / samples as u64), samples)
}

// ─── workflow_trigger ──────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct McpTriggerWorkflowRequest {
    /// Supplied by a joined bridge only. Identifies the origin for recovery.
    #[serde(default)]
    pub session_credential: Option<crate::db::discussion_sessions::SessionCredential>,
    pub workflow_id: String,
    #[serde(default)]
    pub variables: HashMap<String, String>,
    /// The project to run for, checked against the workflow's scope (KT-851).
    /// A bridge token adds its own project when the caller names none.
    #[serde(default)]
    pub project_id: Option<String>,
    /// This run's agent for some Agent steps (KT-1025).
    #[serde(default)]
    pub step_agents: Option<crate::models::StepAgents>,
}

crate::debug_without_secrets!(McpTriggerWorkflowRequest { workflow_id, project_id, step_agents, session_credential; masked: variables });

#[derive(Debug, Serialize)]
pub struct McpTriggerWorkflowResponse {
    pub run_id: String,
    pub workflow_id: String,
    pub workflow_name: String,
    pub status: String,
    pub started_at: chrono::DateTime<Utc>,
    /// Average duration over the last N completed runs of this workflow,
    /// in milliseconds. `None` when no completed history yet.
    pub expected_duration_ms: Option<u64>,
    /// How many completed runs the average was computed from. `0` means
    /// `next_check.confidence` is `no_baseline`.
    pub samples: u32,
    pub next_check: NextCheck,
}

/// POST /api/mcp/workflow-trigger
///
/// JSON wrapper around the existing `POST /api/workflows/:id/trigger`
/// SSE handler. Creates the run through the same launcher as the UI route
/// (variable preflight + encrypted snapshot + insert), but returns the
/// run_id + smart-polling hint synchronously instead of streaming events.
pub async fn workflow_trigger(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Json(req): Json<McpTriggerWorkflowRequest>,
) -> Json<ApiResponse<McpTriggerWorkflowResponse>> {
    // A token's estimate uses only the runs it may see.
    let visibility = crate::api::workflows::run_visibility(&bridge);
    // Compute the smart-polling hint BEFORE we insert the new run, so
    // the sample count reflects only history (the new pending run
    // doesn't influence its own ETA).
    let wf_id_for_avg = req.workflow_id.clone();
    let history = state
        .db
        .with_conn(move |conn| {
            crate::db::workflows::list_runs_paginated_visible(
                conn,
                &wf_id_for_avg,
                Some(RUN_AVG_LIMIT),
                None,
                visibility.as_ref(),
                false,
            )
        })
        .await
        .unwrap_or_default();
    let (expected_duration_ms, samples) = avg_workflow_duration_ms(&history);
    let next_check = next_check_initial(expected_duration_ms, samples);

    let launch_cli_session_id = if let Some(credential) = req.session_credential {
        match state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_sessions::launch_owner(conn, Some(&credential), None)
            })
            .await
        {
            Ok(session) => session,
            Err(error) => {
                return Json(ApiResponse::err_coded(
                    crate::models::ApiErrorCode::PeerSession,
                    error.to_string(),
                ))
            }
        }
    } else {
        None
    };
    // A run an agent starts is held to that agent's level: the
    // opener is recorded for the reserved id before the run row exists, and
    // forgotten if the run is then not created.
    let run_id = Uuid::new_v4().to_string();
    let opener = bridge
        .as_ref()
        .map(|axum::Extension(caller)| caller.trust_origin());
    if let Some(opener) = opener.clone() {
        let opened = run_id.clone();
        let recorded = state
            .db
            .with_conn(move |conn| {
                crate::db::trust::record_opener(
                    conn,
                    crate::db::trust::Opened::Run(&opened),
                    &opener,
                )
            })
            .await;
        if let Err(error) = recorded {
            return Json(ApiResponse::err(format!("DB error: {error}")));
        }
    }
    let created = crate::api::workflows::create_manual_run_coded(
        &state,
        &req.workflow_id,
        req.variables,
        Default::default(),
        crate::core::launch_context::LaunchContext {
            launch_cli_session_id,
            requested_project_id: req.project_id,
            step_agents: req.step_agents.unwrap_or_default(),
            ..Default::default()
        },
        run_id.clone(),
        None,
    )
    .await;
    let (wf, run) = match created {
        Ok(created) => created,
        Err(error) => {
            if opener.is_some() {
                let opened = run_id.clone();
                let _ = state
                    .db
                    .with_conn(move |conn| {
                        crate::db::trust::forget_opener(
                            conn,
                            crate::db::trust::Opened::Run(&opened),
                        )
                    })
                    .await;
            }
            // KT-2323 — an agents refusal: English for the agent, coded beside it.
            return Json(crate::workflows::run_preflight::launch_refusal_response(
                error,
            ));
        }
    };

    tracing::info!(
        "MCP triggered workflow run {} for workflow {}",
        run.id,
        wf.name
    );

    // Agent-triggered runs are as unattended as cron runs — same webhook
    // contract on a non-success terminal state (best-effort, bounded).
    let started_at = run.started_at;
    let (run_id, workflow_id, workflow_name) = (run.id.clone(), wf.id.clone(), wf.name.clone());
    crate::api::workflows::spawn_manual_run(&state, wf, run, None, true);

    Json(ApiResponse::ok(McpTriggerWorkflowResponse {
        run_id,
        workflow_id,
        workflow_name,
        status: "Pending".into(),
        started_at,
        expected_duration_ms,
        samples,
        next_check,
    }))
}

// ─── workflow_run_status ───────────────────────────────────────────────

#[derive(Debug, Serialize)]
pub struct StepResultSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal_stop: Option<String>,
    pub step_name: String,
    pub status: String,
    pub started_at: Option<chrono::DateTime<Utc>>,
    pub duration_ms: u64,
    /// `null` when the runtime cannot honestly measure this step. Consumers
    /// must inspect `tokens_status` instead of treating an unknown value as 0.
    pub tokens_used: Option<u64>,
    /// Explicit measurement state for steps whose usage may be unavailable.
    /// BatchQuickPrompt carries this in its structured envelope; an Agent step
    /// whose runtime reported no usage is `not_measured`; measured and
    /// deterministic steps omit it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens_status: Option<String>,
    /// First ~200 chars of the step output (truncated for token economy).
    /// MCP callers fetch the full body via `GET /api/workflows/<id>/runs/<run_id>`
    /// only when they need it.
    pub output_excerpt: String,
    pub step_type: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct McpRunStatusResponse {
    pub run_id: String,
    pub workflow_id: String,
    pub status: String,
    pub started_at: chrono::DateTime<Utc>,
    pub finished_at: Option<chrono::DateTime<Utc>>,
    pub elapsed_ms: u64,
    pub current_step: Option<String>,
    /// Latest tool call of the step in progress, when its runtime reports one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_activity: Option<AgentActivity>,
    pub step_count: u32,
    pub tokens_used: u64,
    pub steps: Vec<StepResultSummary>,
    /// Average duration of completed history for this workflow.
    /// Same value the trigger response carried.
    pub expected_duration_ms: Option<u64>,
    pub samples: u32,
    /// `None` when the run is terminal — no point in scheduling another
    /// poll, the caller can read `status` to decide what to do.
    pub next_check: Option<NextCheck>,
}

const OUTPUT_EXCERPT_MAX_CHARS: usize = 200;

fn excerpt(s: &str) -> String {
    // Stored output may predate value-based scrubbing. Masked whole, before the
    // cut, and memoized: a client polls this route (KT-2285).
    let s = crate::core::stored_redaction::redact_memoized(s);
    // Char-boundary-safe truncation (matches the `feedback_rust_str_slicing` memory).
    // Cut before copying: a memo hit shares the whole masked text.
    match s.char_indices().nth(OUTPUT_EXCERPT_MAX_CHARS) {
        None => s.to_string(),
        Some((cut, _)) => format!("{}…", &s[..cut]),
    }
}

fn step_tokens_measurement(step: &StepResult) -> (Option<u64>, Option<String>) {
    if matches!(step.status, RunStatus::Running | RunStatus::Pending) {
        return (None, Some("in_progress".to_string()));
    }
    if step.step_kind.as_deref() != Some("BatchQuickPrompt") {
        let status = step
            .tokens_used
            .is_none()
            .then(|| "not_measured".to_string());
        return (step.tokens_used, status);
    }
    let status = crate::workflows::template::extract_step_envelope(&step.output)
        .and_then(|envelope| serde_json::from_str::<serde_json::Value>(&envelope.data_json).ok())
        .and_then(|data| {
            data.get("tokens_status")
                .and_then(|value| value.as_str())
                .map(str::to_string)
        });
    match status.as_deref() {
        Some("measured" | "partial") => (step.tokens_used, status),
        Some(_) => (None, status),
        None => (None, Some("unavailable_legacy_batch".to_string())),
    }
}

fn is_terminal_status(status: &RunStatus) -> bool {
    // Single source of truth — RunStatus::is_terminal is exhaustive-matched,
    // so a future variant can't diverge between this surface and the guards.
    status.is_terminal()
}

/// GET /api/mcp/workflow-run-status/:run_id
pub async fn workflow_run_status(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Path(run_id): Path<String>,
) -> Json<ApiResponse<McpRunStatusResponse>> {
    let visibility = crate::api::workflows::run_visibility(&bridge);
    let run_id_lookup = run_id.clone();
    let mut run = match state
        .db
        .with_conn(move |conn| crate::db::workflows::get_run(conn, &run_id_lookup))
        .await
    {
        Ok(Some(r)) => r,
        Ok(None) => return Json(ApiResponse::err("Run not found")),
        Err(e) => return Json(ApiResponse::err(format!("DB error: {}", e))),
    };

    let workflow_id = run.workflow_id.clone();
    let history = state
        .db
        .with_conn({
            let wf_id = workflow_id.clone();
            move |conn| {
                crate::db::workflows::list_runs_paginated_visible(
                    conn,
                    &wf_id,
                    Some(RUN_AVG_LIMIT + 1),
                    None,
                    visibility.as_ref(),
                    false,
                )
            }
        })
        .await
        .unwrap_or_default();
    // Exclude the current run from the history — its in-flight state
    // would skew the average if it's a long-running one.
    let history: Vec<WorkflowRun> = history.into_iter().filter(|r| r.id != run.id).collect();
    let (expected_duration_ms, samples) = avg_workflow_duration_ms(&history);

    let now = Utc::now();
    let end = run.finished_at.unwrap_or(now);
    let elapsed_ms = (end - run.started_at).num_milliseconds().max(0) as u64;

    let next_check = if is_terminal_status(&run.status) {
        None
    } else {
        Some(next_check_polling(
            expected_duration_ms,
            elapsed_ms,
            samples,
        ))
    };

    crate::workflows::run_effect::prepare_history(&mut run);
    let in_flight = run
        .step_results
        .last()
        .filter(|s| matches!(s.status, RunStatus::Running | RunStatus::Pending));
    let current_step = in_flight.map(|s| s.step_name.clone());
    let current_activity = in_flight.and_then(|s| s.last_activity.clone());

    // Masked off the runtime thread: a first read of a 5 MB run takes seconds.
    let step_results = std::mem::take(&mut run.step_results);
    let Ok((step_results, excerpts)) = tokio::task::spawn_blocking(move || {
        let excerpts: Vec<String> = step_results.iter().map(|s| excerpt(&s.output)).collect();
        (step_results, excerpts)
    })
    .await
    .inspect_err(|error| tracing::error!("masking the step outputs of a run failed: {error}")) else {
        return Json(ApiResponse::err("Failed to mask the run's step outputs"));
    };
    let steps: Vec<StepResultSummary> = step_results
        .iter()
        .zip(excerpts)
        .map(|(s, output_excerpt)| {
            let (tokens_used, tokens_status) = step_tokens_measurement(s);
            StepResultSummary {
                terminal_stop: s.terminal_stop.clone(),
                step_name: s.step_name.clone(),
                status: format!("{:?}", s.status),
                started_at: s.started_at,
                duration_ms: s.duration_ms,
                tokens_used,
                tokens_status,
                output_excerpt,
                step_type: s.step_kind.clone(),
            }
        })
        .collect();

    let step_count = steps.len() as u32;

    Json(ApiResponse::ok(McpRunStatusResponse {
        run_id: run.id,
        workflow_id,
        status: format!("{:?}", run.status),
        started_at: run.started_at,
        finished_at: run.finished_at,
        elapsed_ms,
        current_step,
        current_activity,
        step_count,
        tokens_used: run.tokens_used,
        steps,
        expected_duration_ms,
        samples,
        next_check,
    }))
}

// ─── qp_run ────────────────────────────────────────────────────────────

#[derive(Deserialize)]
pub struct McpQpRunRequest {
    #[serde(default)]
    pub session_credential: Option<crate::db::discussion_sessions::SessionCredential>,
    pub qp_id: String,
    /// Variable values for the QP's `{{var}}` placeholders. Missing
    /// keys for required variables → 400 like the existing batch path.
    #[serde(default)]
    pub vars: HashMap<String, String>,
    /// Optional agent override — defaults to the QP's declared agent.
    #[serde(default)]
    pub agent: Option<AgentType>,
    /// Optional project override — defaults to the QP's project_id, else
    /// (KT-2209) the calling agent's project: see [`launch_project`].
    #[serde(default)]
    pub project_id: Option<String>,
    /// KT-2209 — the project of the discussion the bridge runs in, sent only
    /// when the agent names no `project_id`. Used only for a QP without a
    /// project, and never for a bridge token (see [`launch_project`]).
    #[serde(default)]
    pub fallback_project_id: Option<String>,
    /// Optional discussion title prefix. Defaults to the QP name +
    /// " — MCP run".
    #[serde(default)]
    pub title: Option<String>,
    /// KT-2209 — `Direct` (default) or `Isolated`: the discussion gets its own
    /// git worktree and branch of the project before its agent runs. Checked
    /// like the HTTP batch route (`quick_prompts::batch_workspace`).
    #[serde(default)]
    pub workspace_mode: Option<String>,
    /// KT-2209 — Isolated only: the commit the worktree starts from. Default:
    /// the project's default branch.
    #[serde(default)]
    pub base_branch: Option<String>,
    /// Deterministic source-discussion context for a launch proposed inline
    /// from a discussion (KT-476). Server-owned: never accepted from the
    /// wire, so an MCP caller cannot spoof another project's environment.
    #[serde(skip)]
    pub launch: Option<crate::core::launch_context::LaunchContext>,
}

crate::debug_without_secrets!(McpQpRunRequest { qp_id, agent, project_id, fallback_project_id, title, workspace_mode, base_branch, launch, session_credential; masked: vars });

/// KT-2209 — the project a `qp_run` / `qp_batch_run` launch runs in when the
/// request names none: the QP's own, else the caller's. A bridge token's
/// caller is its token's project (`caller_scope = Some(project)`, which the
/// agent cannot choose; admission already adds it to the body). Without a
/// token, the bridge sends its discussion's project as `fallback`: it never
/// wins over the QP's own project, and a token caller never uses it.
pub(crate) fn launch_project(
    named: Option<&str>,
    quick_prompt: Option<&str>,
    caller_scope: Option<&Option<String>>,
    fallback: Option<&str>,
) -> Option<String> {
    // A blank id (empty or spaces) is no project: it never shadows the next one.
    let given = |id: Option<&str>| {
        id.map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
    };
    given(named)
        .or_else(|| given(quick_prompt))
        .or_else(|| match caller_scope {
            Some(token_project) => given(token_project.as_deref()),
            None => given(fallback),
        })
}

#[derive(Debug, Serialize)]
pub struct McpQpRunResponse {
    pub disc_id: String,
    pub qp_id: String,
    pub qp_name: String,
    pub agent: String,
    /// Average first-agent-reply duration across all prior launches of
    /// this QP (from `qp_versions` metrics). `None` when no history.
    pub expected_duration_ms: Option<u64>,
    pub samples: u32,
    pub next_check: NextCheck,
}

/// Render a QP template substituting `{{var}}` placeholders. Mirrors
/// the front-end's `renderTemplate` so the server-side path produces
/// the same prompt the UI would have sent.
#[cfg(any(test, feature = "test-support"))]
fn render_qp_template(template: &str, vars: &HashMap<String, String>) -> String {
    let mut out = template.to_string();
    for (k, v) in vars {
        let placeholder = format!("{{{{{}}}}}", k);
        out = out.replace(&placeholder, v);
    }
    out
}

/// POST /api/mcp/qp-run
///
/// One-shot Quick Prompt launch :
///   1. Loads the QP, renders the template with the agent-supplied vars.
///   2. Creates a single-item batch (= 1 disc) via `create_batch_run`.
///   3. Commits a dispatch obligation with the child and wakes the dispatcher.
///   4. Returns disc_id + ETA hint. The agent then `disc_load_other`s
///      to read the result once `next_check.wait_seconds` elapsed.
///
/// The durable dispatcher owns kickoff; callers need neither an SSE consumer
/// nor a separate request to start the agent.
pub async fn qp_run(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Json(req): Json<McpQpRunRequest>,
) -> Json<ApiResponse<McpQpRunResponse>> {
    // A token's estimate counts only its project's launches.
    let opener = bridge.as_ref().map(|caller| caller.0.trust_origin());
    qp_run_scoped(&state, bridge.map(|caller| caller.0.project), req, opener).await
}

/// `qp_run` with the launches its estimate may count: `Some(project)` for an
/// agent caller (`Some(None)`: a project-less one, which counts none),
/// `None` for a human. `opener` is the agent's launch, when an agent runs it:
/// the run it opens is held to that launch's level.
pub async fn qp_run_scoped(
    state: &AppState,
    metrics_scope: Option<Option<String>>,
    req: McpQpRunRequest,
    opener: Option<crate::db::trust::TrustOrigin>,
) -> Json<ApiResponse<McpQpRunResponse>> {
    let state = state.clone();
    if req.qp_id.is_empty() {
        return Json(ApiResponse::err("qp_id is required"));
    }

    let qp_lookup = req.qp_id.clone();
    let qp_loaded = state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::get_quick_prompt(conn, &qp_lookup))
        .await;
    let mut qp = match qp_loaded {
        Ok(Some(q)) => q,
        Ok(None) => return Json(ApiResponse::err("Quick prompt not found")),
        Err(e) => return Json(ApiResponse::err(format!("DB error: {}", e))),
    };
    let approval_prompt = qp.clone();
    if let Err(error) = state
        .db
        .with_read_conn(move |conn| {
            crate::core::repository_resources::ensure_quick_prompt_execution_approved(
                conn,
                &approval_prompt,
            )
            .map_err(anyhow::Error::msg)
        })
        .await
    {
        return Json(ApiResponse::err(format!("preflight_failed:{error}")));
    }

    let launch = req.launch.clone().unwrap_or_default();
    // A blank `project_id` is no project: the QP's own still applies.
    let target_project_id = launch_project(
        req.project_id.as_deref(),
        qp.project_id.as_deref(),
        None,
        None,
    );
    // KT-2209 — an agent that names no project keeps the QP's own; a QP with
    // none runs in the calling agent's project (see `launch_project`).
    let project_id = launch
        .effective_project_id(target_project_id.as_deref())
        .map(str::to_owned)
        .or_else(|| {
            launch_project(
                None,
                None,
                metrics_scope.as_ref(),
                req.fallback_project_id.as_deref(),
            )
        });
    let (workspace_mode, base_branch) = match crate::api::quick_prompts::batch_workspace(
        req.workspace_mode.as_deref(),
        req.base_branch.as_deref(),
        project_id.as_deref(),
    ) {
        Ok(workspace) => workspace,
        Err(error) => return Json(ApiResponse::err(error)),
    };
    if let (true, Some(project)) = (workspace_mode == "Isolated", project_id.as_deref()) {
        if let Err(error) = crate::api::quick_prompts::isolated_base_resolves(
            &state,
            project,
            base_branch.as_deref(),
        )
        .await
        {
            return Json(ApiResponse::err(error));
        }
    }
    // KT-2323 — an agent that cannot start here creates nothing, not even the
    // variable snapshot prepared next.
    let agent = req.agent.clone().unwrap_or_else(|| qp.agent.clone());
    if let Some(refusal) = crate::workflows::run_preflight::quick_prompt_launch_refusal(
        &state,
        &qp.name,
        &[(agent, qp.connection_id.as_deref())],
    )
    .await
    {
        return Json(refusal);
    }
    let (secret, retention_days) = {
        let config = state.config.read().await;
        let Some(secret) = config.encryption_secret.clone() else {
            return Json(ApiResponse::err(
                "Variable preflight unavailable: encryption key missing",
            ));
        };
        (secret, config.server.execution_variable_retention_days)
    };
    let declarations = crate::models::declarations_with_template_environment_variables(
        &qp.prompt_template,
        &qp.variables,
    );
    let supplied = req.vars.clone();
    let selected_project = project_id.clone();
    let launch_context = launch.context.clone();
    let launch_discussion_id = launch.discussion_id.clone();
    let execution_id = Uuid::new_v4().to_string();
    let snapshot_run_id = execution_id.clone();
    let prepared = state
        .db
        .with_conn(move |conn| {
            crate::core::execution_variables::prepare(
                conn,
                crate::core::execution_variables::PrepareRequest {
                    declarations: &declarations,
                    supplied: &supplied,
                    context: &launch_context,
                    project_id: selected_project.as_deref(),
                    discussion_id: launch_discussion_id.as_deref(),
                    environment_ref: "project_mcp_configs",
                    run_kind: "quick_prompt",
                    run_id: &snapshot_run_id,
                    encryption_secret: &secret,
                    retention_days,
                },
            )
        })
        .await;
    match prepared {
        Ok(Ok(_)) => {}
        Ok(Err(failures)) => {
            return Json(ApiResponse::err(format!(
                "preflight_failed:{}",
                serde_json::to_string(&failures).unwrap_or_default()
            )))
        }
        Err(error) => {
            return Json(ApiResponse::err(format!(
                "Variable preflight failed: {error}"
            )))
        }
    }

    // Native callers expose no target override. Preserve the legacy MCP
    // override path without transplanting saved generation controls to it.
    let launch_model_tiers = if req.agent.is_none() {
        Some(state.config.read().await.agents.model_tiers.clone())
    } else {
        None
    };

    // Agent override (mutates the QP clone so create_batch_run carries it)
    if let Some(a) = req.agent {
        qp.agent = a;
    }

    let title = req
        .title
        .clone()
        .unwrap_or_else(|| format!("{} — MCP run", qp.name));
    let batch_name = format!("MCP · {} · {}", qp.name, Utc::now().format("%H:%M:%S"));

    let (author_pseudo, author_avatar_email) = {
        let config = state.config.read().await;
        (
            config.server.pseudo.clone(),
            config.server.avatar_email.clone(),
        )
    };

    let items = vec![crate::db::batch_launch::BatchItemInput {
        title: title.clone(),
        prompt: qp.prompt_template.clone(),
        agent_override: None,
    }];
    let qp_for_create = qp.clone();
    let batch_run_id = Uuid::new_v4().to_string();
    let outcome = match state
        .db
        .with_conn(move |conn| {
            let opened = crate::db::trust::Opened::Run(&batch_run_id);
            if let Some(opener) = &opener {
                crate::db::trust::record_opener(conn, opened, opener)?;
            }
            let created = crate::db::batch_launch::create_batch_run_with_launch_settings(
                conn,
                crate::db::batch_launch::CreateBatchRunInput {
                    quick_prompt: &qp_for_create,
                    items,
                    batch_name: Some(batch_name),
                    project_id,
                    parent_run_id: None,
                    author_pseudo,
                    author_avatar_email,
                    language: "fr".into(),
                    workspace_mode,
                    chain_prompt_ids: Vec::new(),
                    base_branch,
                    chain_batch_items: Vec::new(),
                    group_concurrency_limit: None,
                },
                Some(batch_run_id.clone()),
                std::slice::from_ref(&execution_id),
                launch_model_tiers.as_ref(),
                req.session_credential.as_ref(),
            );
            if created.is_err() && opener.is_some() {
                crate::db::trust::forget_opener(conn, opened)?;
            }
            created
        })
        .await
    {
        Ok(o) => o,
        Err(e) => return Json(ApiResponse::err(format!("Failed to create QP run: {}", e))),
    };

    let disc_id = match outcome.discussion_ids.first().cloned() {
        Some(id) => id,
        None => {
            return Json(ApiResponse::err(
                "Batch creation returned no discussion id — internal error",
            ))
        }
    };

    // `create_batch_run` committed the Pending dispatch obligation together
    // with the child discussion. Wake the durable worker; results remain
    // readable through `disc_load_other`.
    state.agent_dispatch_notify.notify_waiters();

    // Smart polling — pull the avg from qp_versions metrics, take the
    // sum-across-all-versions as the dominant signal (the user typically
    // updates the QP body without breaking timing). Versions with fewer
    // than 3 launches don't show up in the metrics aggregator at all so
    // we get clean data.
    let qp_id_for_metrics = req.qp_id.clone();
    let metrics = state
        .db
        .with_conn(move |conn| {
            crate::db::quick_prompts::list_quick_prompt_version_metrics_in(
                conn,
                &qp_id_for_metrics,
                metrics_scope.as_ref().map(|project| project.as_deref()),
            )
        })
        .await
        .unwrap_or_default();

    let total_launches: u32 = metrics.iter().map(|m| m.launches).sum();
    let weighted_ms_sum: u64 = metrics
        .iter()
        .filter_map(|m| m.avg_duration_ms.map(|d| d * m.launches as u64))
        .sum();
    let expected_duration_ms = if total_launches > 0 && weighted_ms_sum > 0 {
        Some(weighted_ms_sum / total_launches as u64)
    } else {
        None
    };
    let next_check = next_check_initial(expected_duration_ms, total_launches);

    tracing::info!(
        "MCP qp_run created disc {} for QP {} ({})",
        disc_id,
        qp.id,
        qp.name
    );

    Json(ApiResponse::ok(McpQpRunResponse {
        disc_id,
        qp_id: qp.id,
        qp_name: qp.name,
        agent: format!("{:?}", qp.agent),
        expected_duration_ms,
        samples: total_launches,
        next_check,
    }))
}

// ─── qp_batch_run (PR2) ─────────────────────────────────────────────────

const MCP_MAX_BATCH_SIZE: usize = 50;

#[derive(Deserialize)]
pub struct McpBatchItem {
    /// Optional discussion title. Defaults to `<qp_name> #<n>`.
    #[serde(default)]
    pub title: Option<String>,
    /// Per-item variable values rendered into the QP template independently.
    #[serde(default)]
    pub vars: HashMap<String, String>,
}

crate::debug_without_secrets!(McpBatchItem { title; masked: vars });

#[derive(Debug, Deserialize)]
pub struct McpQpBatchRunRequest {
    #[serde(default)]
    pub session_credential: Option<crate::db::discussion_sessions::SessionCredential>,
    pub qp_id: String,
    pub items: Vec<McpBatchItem>,
    /// Optional project override — defaults to the QP's project_id, else
    /// (KT-2209) the calling agent's project: see [`launch_project`].
    #[serde(default)]
    pub project_id: Option<String>,
    /// KT-2209 — as [`McpQpRunRequest::fallback_project_id`].
    #[serde(default)]
    pub fallback_project_id: Option<String>,
    #[serde(default)]
    pub batch_name: Option<String>,
    /// KT-2209 — `Direct` (default) or `Isolated`: each child gets its own git
    /// worktree and branch of the project before its agent runs.
    #[serde(default)]
    pub workspace_mode: Option<String>,
    /// KT-2209 — Isolated only: the commit the worktrees start from. Default:
    /// the project's default branch.
    #[serde(default)]
    pub base_branch: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct McpQpBatchRunResponse {
    /// The parent batch run id — poll it via `workflow_run_status` or list
    /// the children via `workflow_run_discussions`.
    pub run_id: String,
    pub qp_id: String,
    pub qp_name: String,
    pub disc_ids: Vec<String>,
    pub batch_total: u32,
    /// Per-item baseline (avg single-launch duration of this QP). The batch
    /// finishes when all items do — treat this as a floor, not the total.
    pub expected_duration_ms: Option<u64>,
    pub samples: u32,
    pub next_check: NextCheck,
}

/// Default a batch item's discussion title.
fn default_batch_item_title(qp_name: &str, idx: usize, provided: Option<&str>) -> String {
    match provided {
        Some(t) if !t.trim().is_empty() => t.trim().to_string(),
        _ => format!("{} #{}", qp_name, idx + 1),
    }
}

/// POST /api/mcp/qp-batch-run
///
/// Fan a Quick Prompt out to N discussions in one call (the deagentified
/// twin of the UI batch flow). Each item renders the QP template with its
/// own `vars`; all children link under one batch run for tracking. Agents
/// are kicked off server-side (fire-and-forget, throttled by the runner's
/// agent semaphore) — the MCP caller reads results via `workflow_run_discussions`.
pub async fn qp_batch_run(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Json(req): Json<McpQpBatchRunRequest>,
) -> Json<ApiResponse<McpQpBatchRunResponse>> {
    // A token's estimate counts only its project's launches.
    let opener = bridge.as_ref().map(|caller| caller.0.trust_origin());
    let metrics_scope = bridge.map(|caller| caller.0.project);
    if req.qp_id.is_empty() {
        return Json(ApiResponse::err("qp_id is required"));
    }
    if req.items.is_empty() {
        return Json(ApiResponse::err("Batch must contain at least 1 item"));
    }
    if req.items.len() > MCP_MAX_BATCH_SIZE {
        return Json(ApiResponse::err(format!(
            "Batch too large: {} items (max {})",
            req.items.len(),
            MCP_MAX_BATCH_SIZE
        )));
    }

    let qp_lookup = req.qp_id.clone();
    let qp = match state
        .db
        .with_conn(move |conn| crate::db::quick_prompts::get_quick_prompt(conn, &qp_lookup))
        .await
    {
        Ok(Some(q)) => q,
        Ok(None) => return Json(ApiResponse::err("Quick prompt not found")),
        Err(e) => return Json(ApiResponse::err(format!("DB error: {}", e))),
    };
    let approval_prompt = qp.clone();
    if let Err(error) = state
        .db
        .with_read_conn(move |conn| {
            crate::core::repository_resources::ensure_quick_prompt_execution_approved(
                conn,
                &approval_prompt,
            )
            .map_err(anyhow::Error::msg)
        })
        .await
    {
        return Json(ApiResponse::err(format!("preflight_failed:{error}")));
    }

    let (secret, retention_days) = {
        let config = state.config.read().await;
        let Some(secret) = config.encryption_secret.clone() else {
            return Json(ApiResponse::err(
                "Variable preflight unavailable: encryption key missing",
            ));
        };
        (secret, config.server.execution_variable_retention_days)
    };
    let assigned_discussion_ids: Vec<String> = req
        .items
        .iter()
        .map(|_| Uuid::new_v4().to_string())
        .collect();
    let declarations = crate::models::declarations_with_template_environment_variables(
        &qp.prompt_template,
        &qp.variables,
    );
    let supplied_items: Vec<HashMap<String, String>> =
        req.items.iter().map(|item| item.vars.clone()).collect();
    // KT-2209 — same project rule as `qp_run`.
    let project_id = launch_project(
        req.project_id.as_deref(),
        qp.project_id.as_deref(),
        metrics_scope.as_ref(),
        req.fallback_project_id.as_deref(),
    );
    // Checked before the variables are prepared: preparing writes resolved
    // values, and a batch that cannot run must leave none behind.
    let (workspace_mode, base_branch) = match crate::api::quick_prompts::batch_workspace(
        req.workspace_mode.as_deref(),
        req.base_branch.as_deref(),
        project_id.as_deref(),
    ) {
        Ok(workspace) => workspace,
        Err(error) => return Json(ApiResponse::err(error)),
    };
    if let (true, Some(project)) = (workspace_mode == "Isolated", project_id.as_deref()) {
        if let Err(error) = crate::api::quick_prompts::isolated_base_resolves(
            &state,
            project,
            base_branch.as_deref(),
        )
        .await
        {
            return Json(ApiResponse::err(error));
        }
    }
    // KT-2323 — as `qp_run`: an agent that cannot start here creates nothing.
    if let Some(refusal) = crate::workflows::run_preflight::quick_prompt_launch_refusal(
        &state,
        &qp.name,
        &[(qp.agent.clone(), qp.connection_id.as_deref())],
    )
    .await
    {
        return Json(refusal);
    }
    let selected_project = project_id.clone();
    let snapshot_ids = assigned_discussion_ids.clone();
    let prepared = state
        .db
        .with_conn(move |conn| {
            supplied_items
                .iter()
                .zip(snapshot_ids.iter())
                .map(|(supplied, run_id)| {
                    crate::core::execution_variables::prepare(
                        conn,
                        crate::core::execution_variables::PrepareRequest {
                            declarations: &declarations,
                            supplied,
                            context: &HashMap::new(),
                            project_id: selected_project.as_deref(),
                            discussion_id: None,
                            environment_ref: "project_mcp_configs",
                            run_kind: "quick_prompt_batch_item",
                            run_id,
                            encryption_secret: &secret,
                            retention_days,
                        },
                    )?
                    .map_err(|failures| {
                        anyhow::anyhow!(
                            "preflight_failed:{}",
                            serde_json::to_string(&failures).unwrap_or_default()
                        )
                    })
                })
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .await;
    if let Err(error) = prepared {
        return Json(ApiResponse::err(error.to_string()));
    }
    let items: Vec<crate::db::batch_launch::BatchItemInput> = req
        .items
        .iter()
        .enumerate()
        .map(|(idx, item)| crate::db::batch_launch::BatchItemInput {
            title: default_batch_item_title(&qp.name, idx, item.title.as_deref()),
            prompt: qp.prompt_template.clone(),
            agent_override: None,
        })
        .collect();

    let (author_pseudo, author_avatar_email) = {
        let config = state.config.read().await;
        (
            config.server.pseudo.clone(),
            config.server.avatar_email.clone(),
        )
    };
    let batch_name = req.batch_name.clone().unwrap_or_else(|| {
        format!(
            "MCP batch · {} · {}",
            qp.name,
            Utc::now().format("%H:%M:%S")
        )
    });

    let qp_for_create = qp.clone();
    let batch_run_id = Uuid::new_v4().to_string();
    let outcome = match state
        .db
        .with_conn(move |conn| {
            let opened = crate::db::trust::Opened::Run(&batch_run_id);
            if let Some(opener) = &opener {
                crate::db::trust::record_opener(conn, opened, opener)?;
            }
            let created = crate::db::batch_launch::create_batch_run_with_launch_settings(
                conn,
                crate::db::batch_launch::CreateBatchRunInput {
                    quick_prompt: &qp_for_create,
                    items,
                    batch_name: Some(batch_name),
                    project_id,
                    parent_run_id: None,
                    author_pseudo,
                    author_avatar_email,
                    language: "fr".into(),
                    workspace_mode,
                    chain_prompt_ids: Vec::new(),
                    base_branch,
                    chain_batch_items: Vec::new(),
                    group_concurrency_limit: None,
                },
                Some(batch_run_id.clone()),
                &assigned_discussion_ids,
                None,
                req.session_credential.as_ref(),
            );
            if created.is_err() && opener.is_some() {
                crate::db::trust::forget_opener(conn, opened)?;
            }
            created
        })
        .await
    {
        Ok(o) => o,
        Err(e) => return Json(ApiResponse::err(format!("Failed to create batch: {}", e))),
    };

    // Flip the "agent working" spinner ON for every child up front — the
    // per-stream BatchRunChildStarted only fires when a child's agent
    // actually begins, so semaphore-queued children would otherwise look
    // crashed (no spinner) until their turn. Each is cleared by its own
    // BatchRunProgress / BatchRunFinished event on completion.
    for disc_id in &outcome.discussion_ids {
        let _ = state.ws_broadcast.send(WsMessage::BatchRunChildQueued {
            run_id: outcome.run_id.clone(),
            discussion_id: disc_id.clone(),
        });
    }

    // Every child already owns a durable Pending dispatch job.
    state.agent_dispatch_notify.notify_waiters();

    // ETA baseline from QP version metrics (per-item single launch).
    let qp_id_for_metrics = req.qp_id.clone();
    let metrics = state
        .db
        .with_conn(move |conn| {
            crate::db::quick_prompts::list_quick_prompt_version_metrics_in(
                conn,
                &qp_id_for_metrics,
                metrics_scope.as_ref().map(|project| project.as_deref()),
            )
        })
        .await
        .unwrap_or_default();
    let total_launches: u32 = metrics.iter().map(|m| m.launches).sum();
    let weighted_ms_sum: u64 = metrics
        .iter()
        .filter_map(|m| m.avg_duration_ms.map(|d| d * m.launches as u64))
        .sum();
    let expected_duration_ms = if total_launches > 0 && weighted_ms_sum > 0 {
        Some(weighted_ms_sum / total_launches as u64)
    } else {
        None
    };
    let next_check = next_check_initial(expected_duration_ms, total_launches);

    tracing::info!(
        "MCP qp_batch_run created run {} with {} discs for QP {}",
        outcome.run_id,
        outcome.batch_total,
        qp.name
    );

    Json(ApiResponse::ok(McpQpBatchRunResponse {
        run_id: outcome.run_id,
        qp_id: qp.id,
        qp_name: qp.name,
        disc_ids: outcome.discussion_ids,
        batch_total: outcome.batch_total,
        expected_duration_ms,
        samples: total_launches,
        next_check,
    }))
}

// ─── workflow_run_discussions (PR2) ─────────────────────────────────────

#[derive(Debug, Serialize)]
pub struct McpRunDiscussionItem {
    pub disc_id: String,
    pub title: String,
    pub agent: String,
    pub message_count: u32,
    pub archived: bool,
    pub created_at: chrono::DateTime<Utc>,
}

#[derive(Debug, Serialize)]
pub struct McpRunDiscussionsResponse {
    pub run_id: String,
    pub disc_count: u32,
    pub discussions: Vec<McpRunDiscussionItem>,
}

/// GET /api/mcp/workflow-run-discussions/:run_id
///
/// List the discussions a run spawned (batch children or workflow
/// BatchQuickPrompt fan-out). Empty for a pure linear workflow. The agent
/// then `disc_load_other`s the ones it cares about.
pub async fn workflow_run_discussions(
    State(state): State<AppState>,
    Path(run_id): Path<String>,
) -> Json<ApiResponse<McpRunDiscussionsResponse>> {
    let run_id_lookup = run_id.clone();
    let discs = match state
        .db
        .with_conn(move |conn| {
            crate::db::discussions::list_discussions_by_run_tree(conn, &run_id_lookup)
        })
        .await
    {
        Ok(d) => d,
        Err(e) => return Json(ApiResponse::err(format!("DB error: {}", e))),
    };

    let discussions: Vec<McpRunDiscussionItem> = discs
        .into_iter()
        .map(|d| McpRunDiscussionItem {
            disc_id: d.id,
            title: d.title,
            agent: format!("{:?}", d.agent),
            message_count: d.message_count,
            archived: d.archived,
            created_at: d.created_at,
        })
        .collect();

    Json(ApiResponse::ok(McpRunDiscussionsResponse {
        run_id,
        disc_count: discussions.len() as u32,
        discussions,
    }))
}

// ─── workflow_wait_for_completion (PR3) ─────────────────────────────────

const WAIT_POLL_INTERVAL_MS: u64 = 1500;
const WAIT_MIN_TIMEOUT_S: u64 = 1;
const WAIT_MAX_TIMEOUT_S: u64 = 60;

/// Clamp the caller-requested long-poll timeout to a safe server window.
fn clamp_wait_timeout(requested: Option<u64>) -> u64 {
    requested
        .unwrap_or(WAIT_MAX_TIMEOUT_S)
        .clamp(WAIT_MIN_TIMEOUT_S, WAIT_MAX_TIMEOUT_S)
}

#[derive(Debug, Deserialize)]
pub struct McpWaitRequest {
    pub run_id: String,
    /// Max seconds to hold the connection waiting for a terminal status.
    /// Clamped server-side to [1, 60]. On timeout the current (non-terminal)
    /// status is returned with `timed_out = true` + a `next_check` hint.
    #[serde(default)]
    pub timeout_s: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct McpWaitResponse {
    pub run_id: String,
    pub workflow_id: String,
    pub status: String,
    pub finished_at: Option<chrono::DateTime<Utc>>,
    pub elapsed_ms: u64,
    pub tokens_used: u64,
    /// True when we returned because the timeout elapsed, not because the
    /// run reached a terminal status.
    pub timed_out: bool,
    /// `None` when terminal; otherwise a polling hint for the next call.
    pub next_check: Option<NextCheck>,
}

/// POST /api/mcp/workflow-wait-for-completion
///
/// Long-poll a run until it reaches a terminal status or `timeout_s`
/// elapses. Saves the agent the back-and-forth of repeated status polls
/// for short runs — one call blocks (up to 60s) and returns the verdict.
pub async fn workflow_wait_for_completion(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<crate::core::bridge_token::BridgeCaller>>,
    Json(req): Json<McpWaitRequest>,
) -> Json<ApiResponse<McpWaitResponse>> {
    let visibility = crate::api::workflows::run_visibility(&bridge);
    if req.run_id.is_empty() {
        return Json(ApiResponse::err("run_id is required"));
    }
    let timeout_s = clamp_wait_timeout(req.timeout_s);
    let deadline = Utc::now() + chrono::Duration::seconds(timeout_s as i64);

    loop {
        let run_id_lookup = req.run_id.clone();
        let run = match state
            .db
            .with_conn(move |conn| crate::db::workflows::get_run(conn, &run_id_lookup))
            .await
        {
            Ok(Some(r)) => r,
            Ok(None) => return Json(ApiResponse::err("Run not found")),
            Err(e) => return Json(ApiResponse::err(format!("DB error: {}", e))),
        };

        let now = Utc::now();
        let end = run.finished_at.unwrap_or(now);
        let elapsed_ms = (end - run.started_at).num_milliseconds().max(0) as u64;

        if is_terminal_status(&run.status) {
            return Json(ApiResponse::ok(McpWaitResponse {
                run_id: run.id,
                workflow_id: run.workflow_id,
                status: format!("{:?}", run.status),
                finished_at: run.finished_at,
                elapsed_ms,
                tokens_used: run.tokens_used,
                timed_out: false,
                next_check: None,
            }));
        }

        if now >= deadline {
            // Timed out still in-flight — hand back a polling hint computed
            // from this workflow's completed history (current run excluded).
            let wf_id = run.workflow_id.clone();
            let run_id_excl = run.id.clone();
            let visibility = visibility.clone();
            let history = state
                .db
                .with_conn(move |conn| {
                    crate::db::workflows::list_runs_paginated_visible(
                        conn,
                        &wf_id,
                        Some(RUN_AVG_LIMIT + 1),
                        None,
                        visibility.as_ref(),
                        false,
                    )
                })
                .await
                .unwrap_or_default();
            let history: Vec<WorkflowRun> = history
                .into_iter()
                .filter(|r| r.id != run_id_excl)
                .collect();
            let (expected_duration_ms, samples) = avg_workflow_duration_ms(&history);
            let next_check = next_check_polling(expected_duration_ms, elapsed_ms, samples);

            return Json(ApiResponse::ok(McpWaitResponse {
                run_id: run.id,
                workflow_id: run.workflow_id,
                status: format!("{:?}", run.status),
                finished_at: run.finished_at,
                elapsed_ms,
                tokens_used: run.tokens_used,
                timed_out: true,
                next_check: Some(next_check),
            }));
        }

        tokio::time::sleep(std::time::Duration::from_millis(WAIT_POLL_INTERVAL_MS)).await;
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use chrono::Duration;

    fn make_run(
        status: RunStatus,
        started: chrono::DateTime<Utc>,
        finished: Option<chrono::DateTime<Utc>>,
    ) -> WorkflowRun {
        WorkflowRun {
            workflow_revision: None,
            outcome: None,
            id: Uuid::new_v4().to_string(),
            workflow_id: "wf-1".into(),
            status,
            trigger_context: None,
            step_results: vec![],
            tokens_used: 0,
            shadow_tokens_used: 0,
            workspace_path: None,
            started_at: started,
            finished_at: finished,
            run_type: "linear".into(),
            batch_total: 0,
            batch_completed: 0,
            batch_failed: 0,
            batch_no_response: 0,
            batch_name: None,
            parent_run_id: None,
            state: ::std::collections::HashMap::new(),
            produced_branches: vec![],
            concurrency_key: None,
            triggered_by_run_id: None,
            relaunched_from_run_id: None,
            relaunched_as_run_id: None,
            project_id: None,
            parent_workflow_id: None,
            parent_workflow_name: None,
            parent_run_started_at: None,
        }
    }

    #[test]
    fn avg_ignores_pending_and_running_runs() {
        let base = Utc::now();
        let runs = vec![
            make_run(RunStatus::Success, base, Some(base + Duration::seconds(60))),
            // Running — should be excluded
            make_run(RunStatus::Running, base, None),
            // Pending — should be excluded
            make_run(RunStatus::Pending, base, None),
            make_run(RunStatus::Failed, base, Some(base + Duration::seconds(120))),
        ];
        let (avg, n) = avg_workflow_duration_ms(&runs);
        // (60_000 + 120_000) / 2 = 90_000
        assert_eq!(avg, Some(90_000));
        assert_eq!(n, 2);
    }

    #[test]
    fn avg_returns_none_when_no_completed_runs() {
        let base = Utc::now();
        let runs = vec![
            make_run(RunStatus::Running, base, None),
            make_run(RunStatus::Pending, base, None),
        ];
        let (avg, n) = avg_workflow_duration_ms(&runs);
        assert_eq!(avg, None);
        assert_eq!(n, 0);
    }

    #[test]
    fn avg_counts_stopped_by_guard_as_completed() {
        // StoppedByGuard is a terminal state — should be included so
        // pathological-run averages naturally pull the next ETA up.
        let base = Utc::now();
        let runs = vec![
            make_run(
                RunStatus::StoppedByGuard,
                base,
                Some(base + Duration::seconds(45)),
            ),
            make_run(
                RunStatus::Cancelled,
                base,
                Some(base + Duration::seconds(15)),
            ),
        ];
        let (_, n) = avg_workflow_duration_ms(&runs);
        assert_eq!(n, 2);
    }

    #[test]
    fn render_qp_template_substitutes_double_braces() {
        let mut vars = HashMap::new();
        vars.insert("name".into(), "PeerAlpha".into());
        vars.insert("count".into(), "3".into());
        let out = render_qp_template("Hi {{name}}, you have {{count}} items", &vars);
        assert_eq!(out, "Hi PeerAlpha, you have 3 items");
    }

    #[test]
    fn render_qp_template_leaves_undeclared_placeholders_untouched() {
        let vars = HashMap::new();
        let out = render_qp_template("Hi {{name}}", &vars);
        // Undeclared placeholders pass through — matches the front-end
        // behaviour, the user sees them in the disc.
        assert_eq!(out, "Hi {{name}}");
    }

    #[test]
    fn excerpt_short_string_returned_verbatim() {
        let out = excerpt("hello");
        assert_eq!(out, "hello");
    }

    #[test]
    fn excerpt_of_a_json_output_loses_the_url_secrets_of_its_strings() {
        let out = excerpt(
            r#"{"next":"https://api.example.com/v1/items?api_key=Qk7SecretValue9","webhook":"https://user:s3cr3t@hooks.example.com/cb"}"#,
        );
        assert_eq!(
            out,
            r#"{"next":"https://api.example.com/v1/items","webhook":"https://hooks.example.com/cb"}"#
        );
    }

    #[test]
    fn excerpt_long_string_truncated_with_ellipsis() {
        let s = "a".repeat(250);
        let out = excerpt(&s);
        // OUTPUT_EXCERPT_MAX_CHARS chars + 1 ellipsis = 201 chars
        assert_eq!(out.chars().count(), OUTPUT_EXCERPT_MAX_CHARS + 1);
        assert!(out.ends_with('…'));
    }

    #[test]
    fn excerpt_is_char_boundary_safe_with_multibyte() {
        // 250 « é » chars × 2 bytes each — naive [..200] slicing
        // would panic on a non-UTF8 boundary. .chars() iteration is
        // boundary-safe by definition.
        let s = "é".repeat(250);
        let out = excerpt(&s);
        assert_eq!(out.chars().count(), OUTPUT_EXCERPT_MAX_CHARS + 1);
    }

    fn batch_step_result(tokens_used: u64, tokens_status: &str) -> StepResult {
        StepResult {
            step_name: "reviewers".into(),
            status: RunStatus::Success,
            output: format!(
                "---STEP_OUTPUT---\n{{\"data\":{{\"tokens_status\":\"{tokens_status}\"}},\"status\":\"OK\",\"summary\":\"batch\"}}\n---END_STEP_OUTPUT---\n[SIGNAL: OK]"
            ),
            tokens_used: Some(tokens_used),
            duration_ms: 10,
            started_at: Some(Utc::now()),
            condition_result: None,
            envelope_detected: Some(true),
            step_kind: Some("BatchQuickPrompt".into()),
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
        }
    }

    #[test]
    fn batch_token_measurement_never_exposes_unknown_as_zero() {
        let unavailable = batch_step_result(0, "unavailable_children_not_measured");
        assert_eq!(
            step_tokens_measurement(&unavailable),
            (None, Some("unavailable_children_not_measured".to_string()))
        );

        let measured = batch_step_result(42, "measured");
        assert_eq!(
            step_tokens_measurement(&measured),
            (Some(42), Some("measured".to_string()))
        );
    }

    #[test]
    fn unmeasured_agent_step_is_reported_as_unknown_not_zero() {
        let mut agent = batch_step_result(0, "unused");
        agent.step_kind = Some("Agent".into());
        agent.tokens_used = None;
        assert_eq!(
            step_tokens_measurement(&agent),
            (None, Some("not_measured".to_string()))
        );
        agent.tokens_used = Some(1_234);
        assert_eq!(step_tokens_measurement(&agent), (Some(1_234), None));
    }

    #[test]
    fn is_terminal_status_matches_terminal_states() {
        assert!(is_terminal_status(&RunStatus::Success));
        assert!(is_terminal_status(&RunStatus::Failed));
        assert!(is_terminal_status(&RunStatus::Cancelled));
        assert!(is_terminal_status(&RunStatus::StoppedByGuard));
        // Non-terminal
        assert!(!is_terminal_status(&RunStatus::Pending));
        assert!(!is_terminal_status(&RunStatus::Running));
        assert!(!is_terminal_status(&RunStatus::WaitingApproval));
    }

    #[test]
    fn default_batch_item_title_uses_provided_when_present() {
        assert_eq!(
            default_batch_item_title("Audit QP", 0, Some("Custom")),
            "Custom"
        );
        assert_eq!(
            default_batch_item_title("Audit QP", 0, Some("  Trimmed  ")),
            "Trimmed"
        );
    }

    #[test]
    fn default_batch_item_title_falls_back_to_indexed_name() {
        assert_eq!(default_batch_item_title("Audit QP", 0, None), "Audit QP #1");
        assert_eq!(default_batch_item_title("Audit QP", 4, None), "Audit QP #5");
        // Blank provided title is treated as absent.
        assert_eq!(
            default_batch_item_title("Audit QP", 2, Some("   ")),
            "Audit QP #3"
        );
    }

    #[test]
    fn clamp_wait_timeout_defaults_and_bounds() {
        assert_eq!(clamp_wait_timeout(None), WAIT_MAX_TIMEOUT_S);
        assert_eq!(clamp_wait_timeout(Some(0)), WAIT_MIN_TIMEOUT_S);
        assert_eq!(clamp_wait_timeout(Some(5)), 5);
        assert_eq!(clamp_wait_timeout(Some(9999)), WAIT_MAX_TIMEOUT_S);
    }
}

#[cfg(test)]
#[path = "mcp_remote_workspace_tests.rs"]
mod workspace_tests;
