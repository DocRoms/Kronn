//! 0.11.0 (KT-317) — persistence for the task-orchestration aggregate.
//!
//! Owns `orchestration_runs`, `task_executions`, their event journal and
//! validation runs (migration 127). The state machine is enforced here: every
//! transition is validated against `TaskExecutionStatus::can_transition_to`,
//! written with the sticky CAS in `run_state::claim_status`, and journaled with
//! an attributed actor — all three atomically. KT-318 provisioning lands its
//! DB-side primitives here — the breadcrumb setters, `block_execution`, and the
//! single ATOMIC `commit_provisioning_checkpoint` (brief + dispatch + Working +
//! task InProgress). The Git-interleaving saga that drives them lives in
//! `crate::api::orchestration`; the protected Git merge (KT-320) is still out of
//! scope.

use std::str::FromStr;

use anyhow::{bail, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};
use uuid::Uuid;

use crate::core::room_lang::RoomLang;
use crate::db::run_state;
use crate::models::{
    AgentType, BlockedReasonCode, CampaignTaskCandidate, CampaignTaskReason,
    CampaignWorkerSelection, CancellationCleanupPolicy, DiscussionMessage, ExecutionRecoveryAction,
    ExecutionTimeoutKind, IntegrationStrategy, LaunchOutcome, LaunchSingleTaskInput,
    MessageChannel, MessageRole, MessageTarget, MessageTargetKind, ModelTier, OrchestrationActor,
    OrchestrationControlState, OrchestrationResiliencePolicy, OrchestrationRun,
    OrchestrationRunInput, OrchestrationRunKind, OrchestrationRunStatus, PlanningActorKind,
    PlanningPlacement, PlanningTaskStatus, PrincipalAttention, ReviewVerdict, TaskExecution,
    TaskExecutionEvent, TaskExecutionLineage, TaskExecutionRecovery, TaskExecutionStatus,
    TaskExecutionValidationRun, ValidationSpec,
};

pub mod lead;

const RUN_STATE_TABLE: &str = "task_executions";

type TerminalWorkerContext = (
    String,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
);

type SpawnedCommitLeaseContext = (String, Option<String>, Option<String>, Option<String>);

// Columns 0..=26 are the KT-317 shape; 27..=29 append attempt_no + the typed worker
// identity (KT-318); 30 appends blocked_reason_code (KT-328); 31 appends the
// exact worker profile (KT-321); 32 appends the principal-authored worker scope;
// 33 appends the launch-time ordered DoD id snapshot; 34 appends the stable
// external API connection identity used by configured HTTP runtimes.
// New columns are appended so no existing index shifts.
const EXEC_COLS: &str = "id, orchestration_run_id, task_id, parent_discussion_id, \
    sub_discussion_id, workspace_id, dispatch_job_id, base_sha, child_branch, \
    worker_agent_type, worker_model, worker_model_tier, status, review_rounds, \
    max_review_rounds, candidate_target_sha, candidate_merge_sha, integrated_sha, \
    backup_ref, blocked_reason, outcome_reason, idempotency_key, created_at, \
    updated_at, finished_at, blocked_from_status, interrupted_from_status, \
    attempt_no, worker_target_kind, worker_cli_session_id, blocked_reason_code, \
    worker_profile_id, worker_scope_json, worker_dod_ids_json, worker_connection_id";

const RUN_COLS: &str = "id, kind, discussion_id, project_id, target_workspace_id, \
    target_branch, max_review_rounds, max_concurrent_executions, token_budget, \
    integration_strategy, validation_json, escalation_notify_url, status, \
    created_at, updated_at, allow_self_review, control_state, control_reason, \
    timeout_secs, max_cli_concurrent_executions, allowed_agents_json, \
    default_worker_json, auto_continue, quota_fallback, quota_fallback_agents_json, \
    reviewer_json";

use super::execution_activity::parse_dt;

fn parse_opt_dt(value: Option<String>) -> Option<DateTime<Utc>> {
    value.map(parse_dt)
}

fn parse_json_column<T: serde::de::DeserializeOwned>(
    idx: usize,
    value: &str,
) -> rusqlite::Result<T> {
    serde_json::from_str(value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(idx, rusqlite::types::Type::Text, error.into())
    })
}

/// Run a closure inside a SAVEPOINT so its writes are atomic whether or not the
/// caller is already in a transaction (savepoints nest and also work at the top
/// level). Rolls back on error.
fn in_savepoint<T>(conn: &Connection, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    conn.execute_batch("SAVEPOINT orch_mut")?;
    match f(conn) {
        Ok(value) => {
            conn.execute_batch("RELEASE orch_mut")?;
            Ok(value)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO orch_mut; RELEASE orch_mut");
            Err(e)
        }
    }
}

// ─── Row mappers ─────────────────────────────────────────────────────────────

fn row_to_run(row: &Row) -> rusqlite::Result<OrchestrationRun> {
    let kind: String = row.get(1)?;
    let strategy: String = row.get(9)?;
    let validation_json: String = row.get(10)?;
    let status: String = row.get(12)?;
    let token_budget: Option<i64> = row.get(8)?;
    let control_state: String = row.get(16)?;
    let allowed_agents_json: String = row.get(20)?;
    let default_worker_json: Option<String> = row.get(21)?;
    let quota_fallback_agents_json: String = row.get(24)?;
    let reviewer_json: Option<String> = row.get(25)?;
    Ok(OrchestrationRun {
        id: row.get(0)?,
        kind: OrchestrationRunKind::from_str(&kind).unwrap_or_default(),
        discussion_id: row.get(2)?,
        project_id: row.get(3)?,
        target_workspace_id: row.get(4)?,
        target_branch: row.get(5)?,
        max_review_rounds: row.get::<_, i64>(6)? as u32,
        max_concurrent_executions: row.get::<_, i64>(7)? as u32,
        token_budget: token_budget.map(|v| v as u64),
        integration_strategy: IntegrationStrategy::from_str(&strategy).unwrap_or_default(),
        validations: serde_json::from_str(&validation_json).unwrap_or_default(),
        escalation_notify_url: row.get(11)?,
        status: OrchestrationRunStatus::from_str(&status).unwrap_or_default(),
        created_at: parse_dt(row.get(13)?),
        updated_at: parse_dt(row.get(14)?),
        allow_self_review: row.get::<_, i64>(15)? != 0,
        control_state: OrchestrationControlState::from_str(&control_state).unwrap_or_default(),
        control_reason: row.get(17)?,
        timeout_secs: row.get::<_, Option<i64>>(18)?.map(|value| value as u32),
        max_cli_concurrent_executions: row.get::<_, i64>(19)? as u32,
        allowed_agents: parse_json_column(20, &allowed_agents_json)?,
        default_worker: default_worker_json
            .as_deref()
            .map(|json| parse_json_column(21, json))
            .transpose()?,
        auto_continue: row.get::<_, i64>(22)? != 0,
        quota_fallback: row.get::<_, i64>(23)? != 0,
        quota_fallback_agents: parse_json_column(24, &quota_fallback_agents_json)?,
        reviewer: reviewer_json
            .as_deref()
            .map(|json| parse_json_column(25, json))
            .transpose()?,
    })
}

/// Parse a nullable resume-checkpoint column strictly. Unlike the primary
/// `status` (which falls back to `Interrupted` so a corrupt row still lands in
/// the reconcile path), a corrupt *checkpoint* has no safe recovery: silently
/// dropping it to `None` — as a bare `.ok()` would — erases the exact resume
/// target the §4bis saga replays against. Surface it as a hard conversion error
/// instead. The migration-127 CHECK makes a bad value unwritable; this is the
/// defense-in-depth guard for a downgraded schema or externally-corrupted DB.
fn parse_checkpoint(
    idx: usize,
    raw: Option<String>,
) -> rusqlite::Result<Option<TaskExecutionStatus>> {
    raw.map(|s| TaskExecutionStatus::from_str(&s))
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                idx,
                rusqlite::types::Type::Text,
                e.to_string().into(),
            )
        })
}

/// Parse the stored `blocked_reason_code` strictly (like [`parse_target_kind`]): a
/// value outside the enum domain is a corrupt row, surfaced as a hard conversion
/// error rather than silently dropped. The column has no SQL CHECK, so this strict
/// read IS the domain guard (KT-328).
fn parse_blocked_reason_code(
    idx: usize,
    raw: Option<String>,
) -> rusqlite::Result<Option<BlockedReasonCode>> {
    raw.map(|s| BlockedReasonCode::from_str(&s))
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(
                idx,
                rusqlite::types::Type::Text,
                e.to_string().into(),
            )
        })
}

/// Map `MessageTargetKind` to its durable DB string (matches the migration-127
/// CHECK domain and the serde snake_case wire form). Kept local to the socle so
/// the shared `discussions` model surface stays untouched by KT-318.
fn target_kind_to_db(kind: Option<MessageTargetKind>) -> Option<&'static str> {
    kind.map(|k| match k {
        MessageTargetKind::DiscussionAgent => "discussion_agent",
        MessageTargetKind::Agent => "agent",
        MessageTargetKind::Cli => "cli",
    })
}

/// Parse the worker identity kind strictly (like [`parse_checkpoint`]): a value
/// outside the domain is a corrupt row, surfaced as a hard conversion error rather
/// than silently coerced to `None` — which would erase the worker's exact identity.
/// The migration-127 CHECK makes a bad value unwritable; this is defense-in-depth.
fn parse_target_kind(
    idx: usize,
    raw: Option<String>,
) -> rusqlite::Result<Option<MessageTargetKind>> {
    match raw.as_deref() {
        None => Ok(None),
        Some("discussion_agent") => Ok(Some(MessageTargetKind::DiscussionAgent)),
        Some("agent") => Ok(Some(MessageTargetKind::Agent)),
        Some("cli") => Ok(Some(MessageTargetKind::Cli)),
        Some(other) => Err(rusqlite::Error::FromSqlConversionFailure(
            idx,
            rusqlite::types::Type::Text,
            format!("unknown worker_target_kind: {other}").into(),
        )),
    }
}

/// Canonical DB string for a worker's provider — the same bare-PascalCase form
/// `discussions` stores `agent` under, so a task worktree's sub-discussion agent
/// and the execution's `worker_agent_type` never diverge. Kept local + exhaustive
/// (adding an `AgentType` fails to compile) so a new provider can't silently map
/// to an empty string.
pub fn agent_type_to_db(a: &AgentType) -> String {
    match a {
        AgentType::ClaudeCode => "ClaudeCode",
        AgentType::Codex => "Codex",
        AgentType::OpenCode => "OpenCode",
        AgentType::Vibe => "Vibe",
        AgentType::GeminiCli => "GeminiCli",
        AgentType::Kiro => "Kiro",
        AgentType::CopilotCli => "CopilotCli",
        AgentType::Ollama => "Ollama",
        AgentType::LiteLlm => "LiteLlm",
        AgentType::Nvidia => "Nvidia",
        AgentType::Custom => "Custom",
    }
    .to_string()
}

pub use super::agent_dispatch::agent_type_from_db;

pub fn model_tier_from_db(s: &str) -> Option<ModelTier> {
    match s {
        "economy" => Some(ModelTier::Economy),
        "default" => Some(ModelTier::Default),
        "reasoning" => Some(ModelTier::Reasoning),
        _ => None,
    }
}

pub fn model_tier_to_db(tier: &ModelTier) -> &'static str {
    match tier {
        ModelTier::Default => "default",
        ModelTier::Economy => "economy",
        ModelTier::Reasoning => "reasoning",
    }
}

fn row_to_execution(row: &Row) -> rusqlite::Result<TaskExecution> {
    let status: String = row.get(12)?;
    Ok(TaskExecution {
        id: row.get(0)?,
        orchestration_run_id: row.get(1)?,
        task_id: row.get(2)?,
        parent_discussion_id: row.get(3)?,
        sub_discussion_id: row.get(4)?,
        workspace_id: row.get(5)?,
        dispatch_job_id: row.get(6)?,
        base_sha: row.get(7)?,
        child_branch: row.get(8)?,
        worker_target_kind: parse_target_kind(28, row.get(28)?)?,
        worker_cli_session_id: row.get(29)?,
        worker_connection_id: row.get::<_, Option<String>>(34)?,
        worker_agent_type: row.get(9)?,
        worker_model: row.get(10)?,
        worker_model_tier: row.get(11)?,
        worker_profile_id: row.get::<_, Option<String>>(31)?,
        worker_scope: row
            .get::<_, Option<String>>(32)?
            .map(|value| parse_json_column(32, &value))
            .transpose()?,
        worker_dod_ids: row
            .get::<_, Option<String>>(33)?
            .map(|value| parse_json_column(33, &value))
            .transpose()?,
        attempt_no: row.get::<_, i64>(27)? as u32,
        // A status string outside the enum is a corrupt row, not a runtime
        // condition — fall back to Interrupted so it lands in the reconcile path
        // rather than crashing a list query.
        status: TaskExecutionStatus::from_str(&status).unwrap_or(TaskExecutionStatus::Interrupted),
        review_rounds: row.get::<_, i64>(13)? as u32,
        max_review_rounds: row.get::<_, i64>(14)? as u32,
        candidate_target_sha: row.get(15)?,
        candidate_merge_sha: row.get(16)?,
        integrated_sha: row.get(17)?,
        backup_ref: row.get(18)?,
        blocked_reason: row.get(19)?,
        blocked_reason_code: parse_blocked_reason_code(30, row.get(30)?)?,
        outcome_reason: row.get(20)?,
        idempotency_key: row.get(21)?,
        created_at: parse_dt(row.get(22)?),
        updated_at: parse_dt(row.get(23)?),
        finished_at: parse_opt_dt(row.get(24)?),
        blocked_from_status: parse_checkpoint(25, row.get(25)?)?,
        interrupted_from_status: parse_checkpoint(26, row.get(26)?)?,
    })
}

fn row_to_event(row: &Row) -> rusqlite::Result<TaskExecutionEvent> {
    let from_status: Option<String> = row.get(3)?;
    let to_status: Option<String> = row.get(4)?;
    let actor_kind: String = row.get(5)?;
    let changes: String = row.get(8)?;
    Ok(TaskExecutionEvent {
        id: row.get(0)?,
        task_execution_id: row.get(1)?,
        action: row.get(2)?,
        from_status: from_status.and_then(|s| TaskExecutionStatus::from_str(&s).ok()),
        to_status: to_status.and_then(|s| TaskExecutionStatus::from_str(&s).ok()),
        actor_kind: PlanningActorKind::from_str(&actor_kind).unwrap_or(PlanningActorKind::Backend),
        actor_id: row.get(6)?,
        actor_session_id: row.get(7)?,
        changes: serde_json::from_str(&changes).unwrap_or(serde_json::Value::Null),
        source_message_id: row.get(9)?,
        created_at: parse_dt(row.get(10)?),
    })
}

fn row_to_validation(row: &Row) -> rusqlite::Result<TaskExecutionValidationRun> {
    Ok(TaskExecutionValidationRun {
        id: row.get(0)?,
        task_execution_id: row.get(1)?,
        candidate_merge_sha: row.get(2)?,
        command: row.get(3)?,
        exit_code: row.get::<_, Option<i64>>(4)?.map(|v| v as i32),
        duration_ms: row.get(5)?,
        output: row.get(6)?,
        quick_exec_id: row.get(7)?,
        created_at: parse_dt(row.get(8)?),
    })
}

// ─── OrchestrationRun ────────────────────────────────────────────────────────

/// Record what a reclaim attempt did, durably.
///
/// KT-373 DoD-11. `tracing` says what happened while the process lived; this
/// says it after it dies. A deletion that actually took gigabytes off the disk
/// must remain answerable later — "what removed this, and on whose authority" is
/// not a question logs can answer once they have rotated.
///
/// Reuses `task_execution_events` rather than adding a table: the execution owns
/// the worktree, the actor kinds already include `backend`, and `changes_json`
/// carries the metrics. A refusal is recorded too — knowing that a cleanup was
/// declined, and why, is what tells a full disk from an unattempted one.
pub fn record_artifact_reclaim(
    conn: &Connection,
    canonical_path: &str,
    outcome: Result<(u64, bool), String>,
) -> Result<()> {
    let execution_id: Option<String> = conn
        .query_row(
            "SELECT task_execution_id FROM discussion_workspaces
              WHERE canonical_path = ?1 AND task_execution_id IS NOT NULL
              ORDER BY updated_at DESC
              LIMIT 1",
            params![canonical_path],
            |row| row.get(0),
        )
        .optional()?;
    // No owning execution means no row this event could hang from. The tracing
    // line still carries it; inventing a placeholder execution would be worse
    // than an audit gap we can name.
    let Some(execution_id) = execution_id else {
        return Ok(());
    };

    let (action, changes) = match outcome {
        Ok((bytes, partial)) => (
            "build_artifacts_reclaimed",
            serde_json::json!({
                "target": canonical_path,
                "bytes_reclaimed": bytes,
                // Say so rather than let a floor be read as a measurement.
                "bytes_are_partial": partial,
            }),
        ),
        Err(reason) => (
            "build_artifacts_refused",
            serde_json::json!({ "target": canonical_path, "reason": reason }),
        ),
    };
    record_execution_event(
        conn,
        &execution_id,
        action,
        None,
        None,
        &OrchestrationActor {
            kind: PlanningActorKind::Backend,
            id: Some("disk-maintenance".to_string()),
            session_id: None,
            source_message_id: None,
            token_declared: false,
        },
        changes,
    )
}

/// Decide, from durable state alone, whether a managed worktree's build
/// artefacts may be reclaimed.
///
/// A terminal execution is **necessary and not sufficient**, which is the whole
/// reason this lives here rather than being inferred at the filesystem layer.
/// Four things must hold, and each has cost someone real work when assumed:
///
/// 1. The workspace is Kronn-`managed`. An `external` row is a checkout the user
///    attached; Kronn never owns its artefacts.
/// 2. Its owning execution reached `Done`/`Failed`/`Cancelled`. Review,
///    integration and validation states are deliberately non-terminal, so this
///    single check already excludes a worktree mid-review.
/// 3. No session is still attached to it. On 2026-08-21 a worktree was cleaned
///    because no compiler was visible; it belonged to a live agent between
///    builds. A session row says so where a process scan cannot.
/// 4. No unreleased worker lease holds its canonical path.
///
/// Returns `Unknown` — which refuses — whenever durable state cannot answer,
/// including the case where no workspace row exists for the path at all. A path
/// nothing claims is an inconsistency to report, not a directory to delete.
pub fn worktree_cleanup_liveness(
    conn: &Connection,
    canonical_path: &str,
) -> Result<crate::core::worktree::ExecutionLiveness> {
    workspace_liveness(conn, canonical_path, false)
}

/// [`worktree_cleanup_liveness`] for the release of a checkout (KT-1676): an
/// execution that never reached a terminal state also counts as finished when
/// its task was closed (`done` or `archived`) and nothing still works in the
/// checkout. A task set to `done` by hand leaves its execution wherever it was,
/// and that checkout would otherwise stay for good. Everything else the plain
/// verdict requires still applies.
pub fn worktree_release_liveness(
    conn: &Connection,
    canonical_path: &str,
) -> Result<crate::core::worktree::ExecutionLiveness> {
    workspace_liveness(conn, canonical_path, true)
}

/// Why an unfinished execution of a closed task still holds its checkout, or
/// `None` when the task is closed and nothing works in it any more (KT-1676).
///
/// Mid-integration states keep it: the backend itself is acting in the
/// checkout. So does a pending or running dispatch, an unsettled commit lease
/// or an attached session of the execution's room.
fn closed_task_blocker(
    conn: &Connection,
    execution_id: &str,
    status: TaskExecutionStatus,
) -> Result<Option<String>> {
    // The execution's own room; an execution without a workspace row has none.
    let disc_id: String = conn
        .query_row(
            "SELECT disc_id FROM discussion_workspaces WHERE task_execution_id = ?1",
            params![execution_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default();
    let disc_id = disc_id.as_str();
    let task_status: Option<String> = conn
        .query_row(
            "SELECT pt.status FROM task_executions te
               JOIN planning_tasks pt ON pt.id = te.task_id
              WHERE te.id = ?1",
            params![execution_id],
            |row| row.get(0),
        )
        .optional()?;
    if !matches!(task_status.as_deref(), Some("done" | "archived")) {
        return Ok(Some(format!(
            "execution {execution_id} is {}, which is not a finished state",
            status.as_str()
        )));
    }
    if matches!(
        status,
        TaskExecutionStatus::Provisioning
            | TaskExecutionStatus::Approved
            | TaskExecutionStatus::Integrating
            | TaskExecutionStatus::Validating
            | TaskExecutionStatus::Applying
    ) {
        return Ok(Some(format!(
            "execution {execution_id} is {}, mid-way through its integration",
            status.as_str()
        )));
    }
    execution_activity_blocker(conn, execution_id, disc_id)
}

/// Why something is still working for `execution_id`, or `None` when nothing is:
/// a pending or running worker dispatch, an unsettled commit lease, or a session
/// attached to the execution's room or bound to it.
fn execution_activity_blocker(
    conn: &Connection,
    execution_id: &str,
    disc_id: &str,
) -> Result<Option<String>> {
    let busy = |sql: &str, key: &str| -> Result<bool> {
        Ok(conn.query_row(sql, params![key], |row| row.get::<_, bool>(0))?)
    };
    if busy(
        "SELECT EXISTS(SELECT 1 FROM agent_dispatch_jobs
                        WHERE discussion_id = ?1 AND status IN ('Pending', 'Running'))",
        disc_id,
    )? {
        return Ok(Some(format!(
            "a worker dispatch of execution {execution_id} is still pending or running"
        )));
    }
    if busy(
        "SELECT EXISTS(SELECT 1 FROM task_execution_commit_leases
                        WHERE task_execution_id = ?1 AND settled_at IS NULL)",
        execution_id,
    )? {
        return Ok(Some(format!(
            "execution {execution_id} holds an unsettled commit lease"
        )));
    }
    // A joined CLI worker sits in the principal room and is bound to the
    // execution; a native one sits in the execution's own room.
    let attached: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM discussion_sessions s
                        WHERE s.status = 'active'
                          AND (s.disc_id = ?2
                               OR s.id IN (SELECT cli_session_id
                                             FROM task_execution_cli_bindings
                                            WHERE task_execution_id = ?1)))",
        params![execution_id, disc_id],
        |row| row.get(0),
    )?;
    if attached {
        return Ok(Some(format!(
            "a session is still attached to execution {execution_id}"
        )));
    }
    Ok(None)
}

/// Why the build dir of a Blocked or Interrupted execution must stay, or `None`
/// when it may be offered for a purge (KT-1691).
///
/// The execution must be Blocked or Interrupted (anything else is running or
/// finished, and judged elsewhere) and nothing may still work for it: no
/// dispatch, no unsettled commit lease, no attached session, no held worker
/// lease on its checkout. The idle age is the caller's to check on the lane.
pub fn stalled_execution_blocker(conn: &Connection, execution_id: &str) -> Result<Option<String>> {
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM task_executions WHERE id = ?1",
            params![execution_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(status) = status else {
        return Ok(Some(format!(
            "execution {execution_id} is not in the database"
        )));
    };
    match TaskExecutionStatus::from_str(&status) {
        Ok(TaskExecutionStatus::Blocked | TaskExecutionStatus::Interrupted) => {}
        Ok(_) => {
            return Ok(Some(format!(
                "execution {execution_id} is {status}, not Blocked or Interrupted"
            )))
        }
        Err(error) => {
            return Ok(Some(format!(
                "execution {execution_id} has an unreadable status: {error}"
            )))
        }
    }
    let disc_id: String = conn
        .query_row(
            "SELECT disc_id FROM discussion_workspaces WHERE task_execution_id = ?1",
            params![execution_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default();
    if let Some(reason) = execution_activity_blocker(conn, execution_id, &disc_id)? {
        return Ok(Some(reason));
    }
    let mut statement = conn.prepare(
        "SELECT canonical_path FROM discussion_workspaces
          WHERE task_execution_id = ?1 AND canonical_path IS NOT NULL",
    )?;
    let paths = statement
        .query_map(params![execution_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for path in paths {
        let held: Option<String> = conn
            .query_row(
                "SELECT branch FROM discussion_workspace_history_leases
                  WHERE canonical_path = ?1 AND released_at IS NULL
                  LIMIT 1",
                params![path],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(branch) = held {
            return Ok(Some(format!(
                "an unreleased worker lease holds {path} on branch {branch}"
            )));
        }
    }
    Ok(None)
}

/// Whether a workspace row of any kind still names `path` (KT-1691): by its live
/// checkout, or by the path a retired row remembers, spelled in full or only by
/// its directory name (a row may have been written under another spelling of
/// the same directory). A worktree no row names belongs to nothing durable; a
/// path with no readable name is treated as named.
pub fn workspace_row_names_path(conn: &Connection, path: &str) -> Result<bool> {
    let name = std::path::Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_default();
    if name.is_empty() {
        return Ok(true);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM discussion_workspaces
                        WHERE canonical_path = ?1 OR workspace_path = ?1
                           OR substr(canonical_path, -(length(?2) + 1)) IN ('/' || ?2, ?3 || ?2)
                           OR substr(workspace_path, -(length(?2) + 1)) IN ('/' || ?2, ?3 || ?2))",
        params![path, name, std::path::MAIN_SEPARATOR_STR],
        |row| row.get(0),
    )?)
}

fn workspace_liveness(
    conn: &Connection,
    canonical_path: &str,
    closed_task_is_finished: bool,
) -> Result<crate::core::worktree::ExecutionLiveness> {
    use crate::core::worktree::ExecutionLiveness;

    let row: Option<(String, String, Option<String>, Option<i64>)> = conn
        .query_row(
            "SELECT ownership, state, task_execution_id, session_pk
               FROM discussion_workspaces
              WHERE canonical_path = ?1
              ORDER BY updated_at DESC
              LIMIT 1",
            params![canonical_path],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;

    let Some((ownership, state, task_execution_id, session_pk)) = row else {
        return Ok(ExecutionLiveness::Unknown(format!(
            "no workspace row claims {canonical_path}, so nothing durable says it is finished"
        )));
    };

    if ownership != "managed" {
        return Ok(ExecutionLiveness::Active(format!(
            "workspace {canonical_path} is {ownership}, not managed by Kronn"
        )));
    }

    let Some(execution_id) = task_execution_id else {
        return Ok(ExecutionLiveness::Unknown(format!(
            "managed workspace {canonical_path} has no owning task execution"
        )));
    };
    let status: Option<String> = conn
        .query_row(
            "SELECT status FROM task_executions WHERE id = ?1",
            params![&execution_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(status) = status else {
        return Ok(ExecutionLiveness::Unknown(format!(
            "execution {execution_id} owning {canonical_path} is missing"
        )));
    };
    let parsed = TaskExecutionStatus::from_str(&status)
        .map_err(|error| anyhow::anyhow!("unreadable execution status {status}: {error}"))?;
    if !parsed.is_terminal() {
        let reason = if closed_task_is_finished {
            closed_task_blocker(conn, &execution_id, parsed)?
        } else {
            Some(format!(
                "execution {execution_id} is {status}, which is not a finished state"
            ))
        };
        if let Some(reason) = reason {
            return Ok(ExecutionLiveness::Active(reason));
        }
    }

    // A finished execution whose workspace is still attached to a live session
    // is exactly the 2026-08-21 shape: the work is over on paper, the agent is
    // still in the directory.
    if state == "attached" {
        if let Some(session_pk) = session_pk {
            let live: Option<String> = conn
                .query_row(
                    "SELECT status FROM discussion_sessions WHERE id = ?1",
                    params![session_pk],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(session_status) = live {
                if session_status == "active" {
                    return Ok(ExecutionLiveness::Active(format!(
                        "session {session_pk} is still attached to {canonical_path}"
                    )));
                }
            }
        }
    }

    let held_lease: Option<String> = conn
        .query_row(
            "SELECT branch FROM discussion_workspace_history_leases
              WHERE canonical_path = ?1 AND released_at IS NULL
              LIMIT 1",
            params![canonical_path],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(branch) = held_lease {
        return Ok(ExecutionLiveness::Active(format!(
            "an unreleased worker lease holds {canonical_path} on branch {branch}"
        )));
    }

    Ok(ExecutionLiveness::Terminal)
}

/// The task and state behind a disk artefact, for the disk view (KT-1318).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskOwnerRow {
    pub execution_id: String,
    pub status: String,
    /// `KT-<n>`, when the task row is still there.
    pub task_ref: Option<String>,
}

fn disk_owner_row(row: &Row<'_>) -> rusqlite::Result<DiskOwnerRow> {
    let number: Option<i64> = row.get(2)?;
    Ok(DiskOwnerRow {
        execution_id: row.get(0)?,
        status: row.get(1)?,
        task_ref: number.map(|n| format!("KT-{n}")),
    })
}

/// The execution a lane target's ownership marker names.
pub fn disk_owner_of_execution(
    conn: &Connection,
    execution_id: &str,
) -> Result<Option<DiskOwnerRow>> {
    Ok(conn
        .query_row(
            "SELECT te.id, te.status, pt.task_number
               FROM task_executions te
               LEFT JOIN planning_tasks pt ON pt.id = te.task_id
              WHERE te.id = ?1",
            params![execution_id],
            disk_owner_row,
        )
        .optional()?)
}

/// The execution a managed worktree (by its checkout path) belongs to.
pub fn disk_owner_of_workspace(
    conn: &Connection,
    canonical_path: &str,
) -> Result<Option<DiskOwnerRow>> {
    Ok(conn
        .query_row(
            "SELECT te.id, te.status, pt.task_number
               FROM discussion_workspaces dw
               JOIN task_executions te ON te.id = dw.task_execution_id
               LEFT JOIN planning_tasks pt ON pt.id = te.task_id
              WHERE dw.canonical_path = ?1
              LIMIT 1",
            params![canonical_path],
            disk_owner_row,
        )
        .optional()?)
}

/// Which lane targets (`target/wt-<lane>`) of a project a live execution still
/// claims, by lane name, with the reason.
///
/// A lane is claimed by every workspace row of the project that still carries a
/// checkout path and whose durable state is not [`ExecutionLiveness::Terminal`]
/// (an unfinished execution, a live session, a held lease, an unmanaged row, or
/// state that cannot answer: all fail closed). A lane no row names — rows of
/// finished executions are retired with their path cleared — is an orphan.
/// KT-1256.
pub(crate) fn live_lane_claims(
    conn: &Connection,
    project_id: &str,
) -> Result<std::collections::HashMap<String, String>> {
    use crate::core::worktree::ExecutionLiveness;

    let mut statement = conn.prepare(
        "SELECT canonical_path FROM discussion_workspaces
          WHERE project_id = ?1 AND canonical_path IS NOT NULL",
    )?;
    let paths = statement
        .query_map(params![project_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut claims = std::collections::HashMap::new();
    for path in paths {
        let Ok(lane) =
            crate::core::task_worker_env::WorkerLane::for_worktree(std::path::Path::new(&path))
        else {
            continue;
        };
        match worktree_cleanup_liveness(conn, &path)? {
            ExecutionLiveness::Terminal => {}
            ExecutionLiveness::Active(reason) | ExecutionLiveness::Unknown(reason) => {
                claims.insert(lane.name, reason);
            }
        }
    }
    Ok(claims)
}

/// Which marked lane targets of a project must stay, by lane name, with why.
///
/// A lane is *not* in the result only when durable state proves it finished:
/// its marker's execution exists and is terminal, no workspace row of that
/// execution is still live (attached session, held lease, unmanaged), and no
/// workspace row of the project claims the lane by path. A missing execution,
/// an unreadable status or any state that cannot answer keeps the lane.
/// KT-1256.
pub fn lane_target_claims(
    conn: &Connection,
    project_id: &str,
    owners: &[crate::core::worktree::LaneOwner],
) -> Result<std::collections::HashMap<String, String>> {
    use crate::core::worktree::ExecutionLiveness;

    let mut claims = live_lane_claims(conn, project_id)?;
    for owner in owners {
        if claims.contains_key(&owner.lane) {
            continue;
        }
        let status: Option<String> = conn
            .query_row(
                "SELECT status FROM task_executions WHERE id = ?1",
                params![&owner.execution_id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(status) = status else {
            claims.insert(
                owner.lane.clone(),
                format!(
                    "execution {} is not in the database, so nothing durable says it finished",
                    owner.execution_id
                ),
            );
            continue;
        };
        match TaskExecutionStatus::from_str(&status) {
            Ok(parsed) if parsed.is_terminal() => {}
            Ok(_) => {
                claims.insert(
                    owner.lane.clone(),
                    format!(
                        "execution {} is {status}, which is not a finished state",
                        owner.execution_id
                    ),
                );
                continue;
            }
            Err(error) => {
                claims.insert(
                    owner.lane.clone(),
                    format!(
                        "execution {} has an unreadable status: {error}",
                        owner.execution_id
                    ),
                );
                continue;
            }
        }
        // A finished execution can still have a workspace row with a live
        // session or an unreleased lease: the same verdict as for its worktree.
        let mut statement = conn.prepare(
            "SELECT canonical_path FROM discussion_workspaces
              WHERE task_execution_id = ?1 AND canonical_path IS NOT NULL",
        )?;
        let paths = statement
            .query_map(params![&owner.execution_id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for path in paths {
            match worktree_cleanup_liveness(conn, &path)? {
                ExecutionLiveness::Terminal => {}
                ExecutionLiveness::Active(reason) | ExecutionLiveness::Unknown(reason) => {
                    claims.insert(owner.lane.clone(), reason);
                    break;
                }
            }
        }
    }
    Ok(claims)
}

/// The lanes durable lineage attributes to an execution, whatever is (or is not)
/// written inside them (KT-1397): every managed workspace row of the project
/// that still names its worktree (`workspace_path` survives the retirement that
/// clears `canonical_path`) and belongs to an execution. The lane derives from
/// that worktree name exactly as provisioning derived it.
///
/// Attribution only names an owner; whether that owner is finished and the
/// worktree gone is still the claims' and the sweep's to prove. A row without
/// an execution, an external workspace or a path no lane derives from is not
/// attributed.
pub fn lane_attributions(
    conn: &Connection,
    project_id: &str,
) -> Result<std::collections::HashMap<String, crate::core::worktree::LaneOwner>> {
    let mut statement = conn.prepare(
        "SELECT task_execution_id, workspace_path FROM discussion_workspaces
          WHERE project_id = ?1 AND ownership = 'managed'
            AND task_execution_id IS NOT NULL AND workspace_path IS NOT NULL
          ORDER BY created_at, id",
    )?;
    let rows = statement
        .query_map(params![project_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut attributed = std::collections::HashMap::new();
    for (execution_id, worktree) in rows {
        let Ok(lane) =
            crate::core::task_worker_env::WorkerLane::for_worktree(std::path::Path::new(&worktree))
        else {
            continue;
        };
        let owner = crate::core::worktree::LaneOwner {
            version: 1,
            lane: lane.name.clone(),
            execution_id,
            worktree,
        };
        // Two executions that derive the same lane name cannot both own it: the
        // lane is then attributed to neither, and stays.
        match attributed.entry(lane.name) {
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(Some(owner));
            }
            std::collections::hash_map::Entry::Occupied(mut slot) => {
                if slot
                    .get()
                    .as_ref()
                    .is_some_and(|known| known.execution_id != owner.execution_id)
                {
                    slot.insert(None);
                }
            }
        }
    }
    Ok(attributed
        .into_iter()
        .filter_map(|(lane, owner)| owner.map(|owner| (lane, owner)))
        .collect())
}

/// Record, once per distinct reason, that a finished execution's checkout was
/// kept by the release (KT-1397): a sweep that runs every half hour must not
/// bury the event log under the same refusal. `true` when it was recorded now.
pub fn record_release_kept_once(
    conn: &Connection,
    exec_id: &str,
    reason: &str,
    actor: &OrchestrationActor,
) -> Result<bool> {
    let changes = serde_json::json!({ "reason": reason });
    let already: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_execution_events
              WHERE task_execution_id = ?1 AND action = 'worktree_release_kept'
                AND changes_json = ?2)",
        params![exec_id, serde_json::to_string(&changes)?],
        |row| row.get(0),
    )?;
    if already {
        return Ok(false);
    }
    record_execution_event(
        conn,
        exec_id,
        "worktree_release_kept",
        None,
        None,
        actor,
        changes,
    )?;
    Ok(true)
}

/// Managed checkouts that outlive a finished execution (KT-1397): one row per
/// terminal (`Done`, `Failed`, `Cancelled`) execution whose managed workspace
/// still names a path on disk. `finished_at` lets the caller leave a recent
/// finish alone; a legacy row without one is old enough by definition.
pub fn terminal_executions_with_checkout(
    conn: &Connection,
) -> Result<Vec<(String, Option<chrono::DateTime<chrono::Utc>>)>> {
    let mut statement = conn.prepare(
        "SELECT te.id, te.finished_at FROM task_executions te
           JOIN discussion_workspaces dw ON dw.task_execution_id = te.id
          WHERE dw.ownership = 'managed' AND dw.canonical_path IS NOT NULL
            AND te.status IN ('Done', 'Failed', 'Cancelled')
          ORDER BY te.finished_at, te.id",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .map(|(id, finished)| {
            let finished = finished
                .and_then(|text| chrono::DateTime::parse_from_rfc3339(&text).ok())
                .map(|at| at.with_timezone(&chrono::Utc));
            (id, finished)
        })
        .collect())
}

/// Managed checkouts of executions that never finished although their task was
/// closed (`done` or `archived`) by hand (KT-1676): the sibling of
/// [`terminal_executions_with_checkout`]. Whether such a checkout may really go
/// is [`worktree_release_liveness`]'s to prove.
pub fn closed_task_executions_with_checkout(conn: &Connection) -> Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT te.id FROM task_executions te
           JOIN discussion_workspaces dw ON dw.task_execution_id = te.id
           JOIN planning_tasks pt ON pt.id = te.task_id
          WHERE dw.ownership = 'managed' AND dw.canonical_path IS NOT NULL
            AND te.status NOT IN ('Done', 'Failed', 'Cancelled')
            AND pt.status IN ('done', 'archived')
          ORDER BY te.id",
    )?;
    let ids = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

/// Every execution of `task_id` that still holds a managed checkout, whatever
/// its state (KT-1676): what closing the task hands to the release, which then
/// judges each one.
pub fn executions_of_task_with_checkout(conn: &Connection, task_id: &str) -> Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT te.id FROM task_executions te
           JOIN discussion_workspaces dw ON dw.task_execution_id = te.id
          WHERE te.task_id = ?1
            AND dw.ownership = 'managed' AND dw.canonical_path IS NOT NULL
          ORDER BY te.id",
    )?;
    let ids = statement
        .query_map(params![task_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

/// One task execution a discussion is the room or the sub-discussion of (KT-2084).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscussionExecution {
    pub execution_id: String,
    /// `KT-<number>` of its task.
    pub task_reference: String,
    pub status: TaskExecutionStatus,
    /// Its managed checkout, while one is recorded.
    pub checkout: Option<String>,
    /// `None` for a legacy row that never recorded it; `Err` holds a stored
    /// value that cannot be read.
    pub finished_at: Option<std::result::Result<DateTime<Utc>, String>>,
}

impl DiscussionExecution {
    /// `<id> (KT-n, Status)`, how a refusal names it.
    pub fn label(&self) -> String {
        format!(
            "{} ({}, {})",
            self.execution_id,
            self.task_reference,
            self.status.as_str()
        )
    }
}

/// Every execution whose parent room or sub-discussion is `disc_id`: what
/// deleting that discussion would cascade away or leave without its room.
pub fn executions_of_discussion(
    conn: &Connection,
    disc_id: &str,
) -> Result<Vec<DiscussionExecution>> {
    let mut statement = conn.prepare(
        "SELECT te.id, t.task_number, te.status, dw.canonical_path, te.finished_at
           FROM task_executions te
           JOIN planning_tasks t ON t.id = te.task_id
           LEFT JOIN discussion_workspaces dw
                  ON dw.task_execution_id = te.id AND dw.ownership = 'managed'
          WHERE te.parent_discussion_id = ?1 OR te.sub_discussion_id = ?1
          ORDER BY te.created_at, te.id",
    )?;
    let rows = statement
        .query_map(params![disc_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(
            |(execution_id, task_number, status, checkout, finished_at)| {
                let status = TaskExecutionStatus::from_str(&status).map_err(|error| {
                    anyhow::anyhow!("execution {execution_id} has an unreadable status: {error}")
                })?;
                Ok(DiscussionExecution {
                    execution_id,
                    task_reference: format!("KT-{task_number}"),
                    status,
                    checkout,
                    finished_at: finished_at.map(|text| {
                        DateTime::parse_from_rfc3339(&text)
                            .map(|at| at.with_timezone(&Utc))
                            .map_err(|_| text)
                    }),
                })
            },
        )
        .collect()
}

/// Why `disc_id` cannot be deleted on this connection now (KT-2084): an execution
/// of it is unfinished or still holds a checkout. Run in the deleting closure, so
/// one launched since the first check is not cascaded away.
pub fn discussion_delete_blocker(conn: &Connection, disc_id: &str) -> Result<Option<String>> {
    Ok(discussion_delete_blockers(conn, disc_id)?.map(|(reason, _)| reason))
}

/// [`discussion_delete_blocker`], with how many of those executions are unfinished
/// (KT-2270): none when finished ones only hold a checkout, with nothing to cancel.
pub fn discussion_delete_blockers(
    conn: &Connection,
    disc_id: &str,
) -> Result<Option<(String, usize)>> {
    let executions = executions_of_discussion(conn, disc_id)?;
    let unfinished = executions
        .iter()
        .filter(|execution| !execution.status.is_terminal())
        .count();
    let held: Vec<String> = executions
        .iter()
        .filter(|execution| !execution.status.is_terminal() || execution.checkout.is_some())
        .map(DiscussionExecution::label)
        .collect();
    Ok((!held.is_empty()).then(|| {
        let reason = if unfinished > 0 {
            format!(
                "task execution(s) {} of this discussion are unfinished or still hold a checkout: cancel them first, then retry",
                held.join(", ")
            )
        } else {
            format!(
                "finished task execution(s) {} of this discussion still hold a checkout: retry once it is released",
                held.join(", ")
            )
        };
        (reason, unfinished)
    }))
}

/// Why something still works for the finished `execution_id` or may come back to its
/// checkout (KT-2084): a live or paused session, a resume job, any holder of the path.
pub fn finished_execution_activity(
    conn: &Connection,
    execution_id: &str,
) -> Result<Option<String>> {
    let (disc_id, checkout): (String, Option<String>) = conn
        .query_row(
            "SELECT disc_id, canonical_path FROM discussion_workspaces WHERE task_execution_id = ?1",
            params![execution_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .unwrap_or_default();
    if let Some(reason) = execution_activity_blocker(conn, execution_id, &disc_id)? {
        return Ok(Some(reason));
    }
    // A paused session is away, not gone; the worker's own session counts even
    // when no binding row names it.
    let session: Option<(i64, String)> = conn
        .query_row(
            "SELECT s.id, s.status FROM discussion_sessions s
              WHERE s.status IN ('active', 'paused')
                AND (s.id IN (SELECT cli_session_id FROM task_execution_cli_bindings
                               WHERE task_execution_id = ?1)
                     OR s.id = (SELECT worker_cli_session_id FROM task_executions
                                 WHERE id = ?1))
              ORDER BY s.id LIMIT 1",
            params![execution_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    if let Some((session, status)) = session {
        return Ok(Some(format!(
            "session {session} of execution {execution_id} is still {status}"
        )));
    }
    let Some(checkout) = checkout else {
        return Ok(None);
    };
    Ok(crate::db::discussion_workspaces::active_holder_of_checkout(
        conn,
        std::path::Path::new(&checkout),
        Some(execution_id),
        &[],
    ))
}

/// The cancel-registry keys under which an agent run of `execution_id` may still
/// be live: its dispatches and resume jobs, and its room's legacy stream.
pub fn execution_cancel_keys(conn: &Connection, execution_id: &str) -> Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT dispatch_job_id FROM task_executions
          WHERE id = ?1 AND dispatch_job_id IS NOT NULL
         UNION SELECT d.id FROM agent_dispatch_jobs d
           JOIN task_executions te ON d.discussion_id = te.sub_discussion_id
          WHERE te.id = ?1
         UNION SELECT 'agent-job:' || j.id FROM agent_resume_jobs j
           JOIN task_executions te ON j.discussion_id = te.sub_discussion_id
          WHERE te.id = ?1
         UNION SELECT sub_discussion_id FROM task_executions
          WHERE id = ?1 AND sub_discussion_id IS NOT NULL",
    )?;
    let keys = statement
        .query_map(params![execution_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(keys)
}

/// Whether `path`, the worktree of `disc_id`, is a task execution's checkout
/// rather than the discussion's own (KT-2084). A managed row with a pinned base
/// is one even once its execution row is gone (only `upsert_managed` sets both).
pub fn is_task_checkout(conn: &Connection, disc_id: &str, path: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_executions WHERE sub_discussion_id = ?1)
             OR EXISTS(SELECT 1 FROM discussion_workspaces
                        WHERE (task_execution_id IS NOT NULL
                               OR (ownership = 'managed' AND base_sha IS NOT NULL))
                          AND (disc_id = ?1 OR canonical_path = ?2 OR workspace_path = ?2))",
        params![disc_id, path],
        |row| row.get(0),
    )?)
}

/// Audit one lane target reclaim against the execution that owned `canonical_path`.
/// The same shape as [`record_artifact_reclaim`], under its own actions so a
/// worktree's `target/` and its lane target are told apart. KT-1256.
pub fn record_lane_target_reclaim(
    conn: &Connection,
    canonical_path: &str,
    lane_target: &str,
    outcome: Result<(u64, bool), String>,
) -> Result<()> {
    let execution_id: Option<String> = conn
        .query_row(
            "SELECT task_execution_id FROM discussion_workspaces
              WHERE canonical_path = ?1 AND task_execution_id IS NOT NULL
              ORDER BY updated_at DESC
              LIMIT 1",
            params![canonical_path],
            |row| row.get(0),
        )
        .optional()?;
    let Some(execution_id) = execution_id else {
        return Ok(());
    };
    record_lane_target_reclaim_for_execution(conn, &execution_id, lane_target, outcome)
}

/// [`record_lane_target_reclaim`] for a lane whose execution is already known:
/// the sweep reads it from the lane's ownership marker.
pub fn record_lane_target_reclaim_for_execution(
    conn: &Connection,
    execution_id: &str,
    lane_target: &str,
    outcome: Result<(u64, bool), String>,
) -> Result<()> {
    let (action, changes) = match outcome {
        Ok((bytes, partial)) => (
            "lane_target_reclaimed",
            serde_json::json!({
                "target": lane_target,
                "bytes_reclaimed": bytes,
                "bytes_are_partial": partial,
            }),
        ),
        Err(reason) => (
            "lane_target_refused",
            serde_json::json!({ "target": lane_target, "reason": reason }),
        ),
    };
    record_execution_event(
        conn,
        execution_id,
        action,
        None,
        None,
        &OrchestrationActor {
            kind: PlanningActorKind::Backend,
            id: Some("disk-maintenance".to_string()),
            session_id: None,
            source_message_id: None,
            token_declared: false,
        },
        changes,
    )
}

/// Is this discussion a worker's execution room?
///
/// KT-398 — a worker gets the full native catalogue, planning-management tools
/// included, even though it has exactly one task whose brief is already in its
/// prompt. Browsing the backlog is the principal's job. Answered here rather
/// than in the tool layer because only the durable lineage knows, and the
/// catalogue is built synchronously.
pub fn discussion_is_execution_room(conn: &Connection, discussion_id: &str) -> Result<bool> {
    let found: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM task_executions WHERE sub_discussion_id = ?1 LIMIT 1",
            params![discussion_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

/// Resolve the durable execution that owns a worker room, including any
/// principal-authored mechanical scope consumed by the HTTP runner.
pub fn get_execution_for_sub_discussion(
    conn: &Connection,
    discussion_id: &str,
) -> Result<Option<TaskExecution>> {
    let execution = conn
        .query_row(
            &format!(
                "SELECT {EXEC_COLS} FROM task_executions WHERE sub_discussion_id = ?1 LIMIT 1"
            ),
            params![discussion_id],
            row_to_execution,
        )
        .optional()
        .map_err(anyhow::Error::from)?;
    validate_loaded_execution(conn, execution)
}

/// Resolve the active execution that durably owns a native worker's worktree.
/// This is the authority boundary for `git_commit`: a directory name that merely
/// looks like `.kronn/worktrees/...` proves nothing.
pub fn managed_working_execution_for_workspace(
    conn: &Connection,
    discussion_id: &str,
    canonical_path: &str,
) -> Result<Option<TaskExecution>> {
    let execution_id: Option<String> = conn
        .query_row(
            "SELECT te.id
               FROM task_executions te
               JOIN discussion_workspaces dw
                 ON dw.id = te.workspace_id
                AND dw.task_execution_id = te.id
              WHERE te.sub_discussion_id = ?1
                AND dw.disc_id = ?1
                AND dw.canonical_path = ?2
                AND dw.ownership = 'managed'
                AND dw.state = 'attached'
                AND te.status = 'Working'
              ORDER BY te.updated_at DESC
              LIMIT 1",
            params![discussion_id, canonical_path],
            |row| row.get(0),
        )
        .optional()?;
    match execution_id {
        Some(execution_id) => get_task_execution(conn, &execution_id),
        None => Ok(None),
    }
}

/// KT-1643 — make the campaign room match a reviewer the caller named
/// explicitly. A delivery's review request is addressed to the room's agent:
/// left as it was created (`no_agent`, a `ClaudeCode` nobody serves), it was
/// orphaned. An agent or remote-model reviewer becomes the room's agent and
/// model and the room answers again; a human reviewer keeps the room
/// human-only, so the review card is the whole conversation. Never called for
/// a campaign that names no reviewer: such a room stays as its owner set it up.
pub fn reconfigure_room_for_reviewer(
    tx: &rusqlite::Transaction<'_>,
    discussion_id: &str,
    reviewer: &crate::models::CampaignReviewer,
) -> Result<()> {
    use crate::models::CampaignReviewerKind;
    match (reviewer.kind, reviewer.agent.as_ref()) {
        (CampaignReviewerKind::Human, _) => {
            crate::db::discussions::set_disc_no_agent_within_tx(tx, discussion_id, true)?;
        }
        (_, Some(agent)) => {
            // One statement: `update_discussion_agent` and `_connection` each
            // open their own transaction, which cannot nest in the caller's.
            tx.execute(
                "UPDATE discussions \
                    SET agent = ?2, participants_json = ?3, model = ?4, \
                        connection_id = ?5, updated_at = ?6 \
                  WHERE id = ?1",
                params![
                    discussion_id,
                    crate::db::discussions::format_agent_type(agent),
                    serde_json::to_string(&[agent])?,
                    reviewer.model,
                    reviewer.connection_id,
                    Utc::now().to_rfc3339(),
                ],
            )?;
            crate::db::discussions::set_disc_no_agent_within_tx(tx, discussion_id, false)?;
        }
        (_, None) => bail!("a non-human reviewer names the agent that reviews"),
    }
    Ok(())
}

/// KT-1643 — say in the campaign room which branch deliveries integrate into,
/// the review budget and who reviews them.
pub fn announce_campaign_rules(
    tx: &rusqlite::Transaction<'_>,
    discussion_id: &str,
    announcement: &str,
) -> Result<()> {
    let message = DiscussionMessage {
        id: format!("orch-campaign-reviewer:{}", Uuid::new_v4()),
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content: announcement.to_string(),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Orchestration,
    };
    crate::db::discussions::insert_message(tx, discussion_id, &message)?;
    Ok(())
}

/// KT-1998 — a model a campaign or a task execution stores (worker, reviewer)
/// goes through the shared rule; blank is still "no model".
fn check_stored_model(role: &str, model: Option<&str>) -> Result<()> {
    crate::models::setup::check_optional_model(model)
        .map_err(|error| anyhow::anyhow!("{role} model: {error}"))
}

pub fn create_orchestration_run(
    conn: &Connection,
    input: &OrchestrationRunInput,
) -> Result<OrchestrationRun> {
    check_stored_model(
        "default worker",
        input
            .default_worker
            .as_ref()
            .and_then(|worker| worker.model.as_deref()),
    )?;
    check_stored_model(
        "reviewer",
        input
            .reviewer
            .as_ref()
            .and_then(|reviewer| reviewer.model.as_deref()),
    )?;
    if input.max_concurrent_executions == 0 {
        bail!("max_concurrent_executions must be at least 1");
    }
    if input.max_cli_concurrent_executions == 0 {
        bail!("max_cli_concurrent_executions must be at least 1");
    }
    if input.max_review_rounds == 0 {
        bail!("max_review_rounds must be at least 1");
    }
    if input.token_budget == Some(0) {
        bail!("token_budget must be positive when set");
    }
    if input
        .token_budget
        .is_some_and(|budget| budget > i64::MAX as u64)
    {
        bail!("token_budget exceeds the durable SQLite range");
    }
    if input.timeout_secs == Some(0) {
        bail!("timeout_secs must be positive when set");
    }
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let validation_json = serde_json::to_string(&input.validations)?;
    let allowed_agents_json = serde_json::to_string(&input.allowed_agents)?;
    let quota_fallback_agents_json = serde_json::to_string(&input.quota_fallback_agents)?;
    let default_worker_json = input
        .default_worker
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let reviewer_json = input
        .reviewer
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    conn.execute(
        &format!(
            "INSERT INTO orchestration_runs ({RUN_COLS}) \
            VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, \
                    ?17, NULL, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25)"
        ),
        params![
            id,
            input.kind.as_str(),
            input.discussion_id,
            input.project_id,
            input.target_workspace_id,
            input.target_branch,
            input.max_review_rounds as i64,
            input.max_concurrent_executions as i64,
            input.token_budget.map(|v| v as i64),
            input.integration_strategy.as_str(),
            validation_json,
            input.escalation_notify_url,
            OrchestrationRunStatus::Active.as_str(),
            now,
            now,
            // DoD-7: no self-review by default; a launcher opt-in (KT-321) is the only
            // path that sets this true.
            0_i64,
            OrchestrationControlState::Running.as_str(),
            input.timeout_secs.map(i64::from),
            input.max_cli_concurrent_executions as i64,
            allowed_agents_json,
            default_worker_json,
            i64::from(input.auto_continue),
            i64::from(input.quota_fallback),
            quota_fallback_agents_json,
            reviewer_json,
        ],
    )?;
    get_orchestration_run(conn, &id)?
        .ok_or_else(|| anyhow::anyhow!("orchestration_run vanished right after insert"))
}

pub fn get_orchestration_run(conn: &Connection, id: &str) -> Result<Option<OrchestrationRun>> {
    conn.query_row(
        &format!("SELECT {RUN_COLS} FROM orchestration_runs WHERE id = ?1"),
        params![id],
        row_to_run,
    )
    .optional()
    .map_err(Into::into)
}

/// KT-2352 — where an execution's worker works: its run's project, else its
/// worker room's (bound to the task's project at launch).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutionReach {
    pub execution_id: String,
    pub project_id: Option<String>,
    /// The run names no project: a campaign of a room that had none.
    pub run_without_project: bool,
}

const EXECUTION_REACH: &str = "SELECT te.id, COALESCE(r.project_id, w.project_id), \
     r.project_id IS NULL FROM task_executions te \
     JOIN orchestration_runs r ON r.id = te.orchestration_run_id \
     LEFT JOIN discussions w ON w.id = te.sub_discussion_id";

fn execution_reach_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ExecutionReach> {
    Ok(ExecutionReach {
        execution_id: row.get(0)?,
        project_id: row.get(1)?,
        run_without_project: row.get(2)?,
    })
}

/// KT-2352 — the live executions a room runs, with where each works.
pub fn live_executions_of_room(
    conn: &Connection,
    discussion_id: &str,
) -> Result<Vec<ExecutionReach>> {
    let mut statement = conn.prepare(&format!(
        "{EXECUTION_REACH} WHERE te.parent_discussion_id = ?1 \
           AND te.status NOT IN ('Done', 'Failed', 'Cancelled')"
    ))?;
    let rows = statement
        .query_map(params![discussion_id], execution_reach_row)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// KT-2352 — where one execution's worker works.
pub fn execution_reach(conn: &Connection, execution_id: &str) -> Result<Option<ExecutionReach>> {
    conn.query_row(
        &format!("{EXECUTION_REACH} WHERE te.id = ?1"),
        params![execution_id],
        execution_reach_row,
    )
    .optional()
    .map_err(Into::into)
}

pub fn get_active_campaign_for_discussion(
    conn: &Connection,
    discussion_id: &str,
) -> Result<Option<OrchestrationRun>> {
    conn.query_row(
        &format!(
            "SELECT {RUN_COLS} FROM orchestration_runs \
             WHERE discussion_id = ?1 AND kind = 'campaign' \
               AND control_state NOT IN ('completed', 'cancelled', 'failed') \
             ORDER BY created_at DESC LIMIT 1"
        ),
        params![discussion_id],
        row_to_run,
    )
    .optional()
    .map_err(Into::into)
}

/// KT-2354 — a room runs one campaign per project: the newest live one of each,
/// newest first.
pub fn active_campaigns_for_discussion(
    conn: &Connection,
    discussion_id: &str,
) -> Result<Vec<OrchestrationRun>> {
    let mut statement = conn.prepare(&format!(
        "SELECT {RUN_COLS} FROM orchestration_runs \
         WHERE discussion_id = ?1 AND kind = 'campaign' \
           AND control_state NOT IN ('completed', 'cancelled', 'failed') \
         ORDER BY created_at DESC, rowid DESC"
    ))?;
    let runs = statement
        .query_map(params![discussion_id], row_to_run)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut seen = std::collections::HashSet::new();
    Ok(runs
        .into_iter()
        .filter(|run| seen.insert(run.project_id.clone()))
        .collect())
}

/// KT-2354 — the room's live campaign that works in `project_id`: its own,
/// else one started without a project.
pub fn active_campaign_for_project(
    conn: &Connection,
    discussion_id: &str,
    project_id: &str,
) -> Result<Option<OrchestrationRun>> {
    let campaigns = active_campaigns_for_discussion(conn, discussion_id)?;
    let own = campaigns
        .iter()
        .position(|run| run.project_id.as_deref() == Some(project_id))
        .or_else(|| campaigns.iter().position(|run| run.project_id.is_none()));
    Ok(own.map(|index| campaigns[index].clone()))
}

/// KT-2354 — ends every live campaign of the room in a project it can no
/// longer run workers on, duplicates included: a later grant starts a new one,
/// never resumes the old branch and rules.
pub fn end_campaigns_the_room_lost(conn: &Connection, discussion_id: &str) -> Result<()> {
    let own = crate::db::discussions::get_discussion(conn, discussion_id)?
        .and_then(|room| room.project_id);
    let mut statement = conn.prepare(
        "SELECT id, project_id FROM orchestration_runs \
         WHERE discussion_id = ?1 AND kind = 'campaign' AND project_id IS NOT NULL \
           AND control_state NOT IN ('completed', 'cancelled', 'failed')",
    )?;
    let live = statement
        .query_map([discussion_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let actor = OrchestrationActor {
        kind: PlanningActorKind::Backend,
        id: Some("scope-withdrawn".to_string()),
        session_id: None,
        source_message_id: None,
        token_declared: false,
    };
    for (run_id, project) in live {
        if !crate::db::discussion_scope::room_runs_workers_on(
            conn,
            discussion_id,
            own.as_deref(),
            &project,
        )? {
            set_orchestration_control_state(
                conn,
                &run_id,
                OrchestrationControlState::Cancelled,
                Some("the room's code access to this project was withdrawn"),
                &actor,
            )?;
        }
    }
    Ok(())
}

fn record_run_event(
    conn: &Connection,
    run_id: &str,
    action: &str,
    from: Option<OrchestrationControlState>,
    to: Option<OrchestrationControlState>,
    actor: &OrchestrationActor,
    changes: serde_json::Value,
) -> Result<()> {
    conn.execute(
        "INSERT INTO orchestration_run_events \
         (id, orchestration_run_id, action, from_state, to_state, actor_kind, actor_id, \
          changes_json, source_message_id, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            Uuid::new_v4().to_string(),
            run_id,
            action,
            from.map(OrchestrationControlState::as_str),
            to.map(OrchestrationControlState::as_str),
            actor.kind.as_str(),
            actor.id,
            serde_json::to_string(&changes)?,
            actor.source_message_id,
            Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

/// Persist an operator/principal campaign hold or terminal outcome. Terminal
/// control states are sticky; resume is accepted only from a non-terminal hold.
pub fn set_orchestration_control_state(
    conn: &Connection,
    run_id: &str,
    to: OrchestrationControlState,
    reason: Option<&str>,
    actor: &OrchestrationActor,
) -> Result<OrchestrationRun> {
    in_savepoint(conn, |conn| {
        let run = get_orchestration_run(conn, run_id)?
            .ok_or_else(|| anyhow::anyhow!("orchestration run not found"))?;
        if run.control_state.is_terminal() && run.control_state != to {
            bail!(
                "terminal orchestration control state {} is sticky",
                run.control_state.as_str()
            );
        }
        if to == OrchestrationControlState::Running {
            let escalated: i64 = conn.query_row(
                "SELECT COUNT(*) FROM task_executions \
                 WHERE orchestration_run_id = ?1 AND status = 'Escalated'",
                [run_id],
                |row| row.get(0),
            )?;
            if escalated > 0 {
                bail!(
                    "cannot resume while {escalated} execution(s) still require a human decision"
                );
            }
        }
        if to == OrchestrationControlState::Completed {
            let active: i64 = conn.query_row(
                "SELECT COUNT(*) FROM task_executions \
                 WHERE orchestration_run_id = ?1 \
                   AND status NOT IN ('Done', 'Failed', 'Cancelled')",
                [run_id],
                |row| row.get(0),
            )?;
            if active > 0 {
                bail!("cannot complete while {active} execution(s) are active");
            }
            let plan = crate::db::planning::get_discussion_plan(conn, &run.discussion_id)?;
            let unfinished = plan
                .active
                .iter()
                .filter(|relation| !relation.task.satisfies_dependents())
                .count();
            if unfinished > 0 {
                bail!(
                    "cannot complete while {unfinished} active plan task(s) are unfinished; cancel the campaign instead"
                );
            }
        }
        if run.control_state != to {
            let coarse = match to {
                OrchestrationControlState::Completed => OrchestrationRunStatus::Completed,
                OrchestrationControlState::Cancelled => OrchestrationRunStatus::Cancelled,
                OrchestrationControlState::Failed => OrchestrationRunStatus::Failed,
                _ => OrchestrationRunStatus::Active,
            };
            conn.execute(
                "UPDATE orchestration_runs \
                 SET control_state = ?2, control_reason = ?3, status = ?4, updated_at = ?5 \
                 WHERE id = ?1",
                params![
                    run_id,
                    to.as_str(),
                    reason,
                    coarse.as_str(),
                    Utc::now().to_rfc3339()
                ],
            )?;
            record_run_event(
                conn,
                run_id,
                "control_state_changed",
                Some(run.control_state),
                Some(to),
                actor,
                serde_json::json!({ "reason": reason }),
            )?;
        }
        get_orchestration_run(conn, run_id)?
            .ok_or_else(|| anyhow::anyhow!("orchestration run vanished after control update"))
    })
}

/// Resolve an explicit worker override, the campaign default, or finally the
/// principal discussion's configured identity. The returned explanation is
/// persisted/surfaced by launch callers so "auto" is never a black box.
pub fn resolve_campaign_worker(
    conn: &Connection,
    run: &OrchestrationRun,
    worker_override: Option<&CampaignWorkerSelection>,
) -> Result<(CampaignWorkerSelection, String)> {
    let (selection, explanation) = if let Some(worker) = worker_override {
        (worker.clone(), "explicit launch override".to_string())
    } else if let Some(worker) = run.default_worker.as_ref() {
        (worker.clone(), "campaign default worker".to_string())
    } else {
        let discussion = crate::db::discussions::get_discussion(conn, &run.discussion_id)?
            .ok_or_else(|| anyhow::anyhow!("principal discussion vanished"))?;
        let target = if crate::agents::runner::is_http_chat_agent(&discussion.agent) {
            MessageTarget::discussion_agent(discussion.agent.clone())
        } else {
            MessageTarget::agent(discussion.agent.clone())
        };
        (
            CampaignWorkerSelection {
                target: target.with_tier(discussion.tier),
                model: discussion.model,
                profile_id: discussion.profile_ids.first().cloned(),
            },
            "automatic fallback to the principal discussion identity".to_string(),
        )
    };
    if !run.allowed_agents.is_empty()
        && !run
            .allowed_agents
            .iter()
            .any(|agent| agent == &selection.target.agent_type)
    {
        bail!("selected agent is not allowed by the campaign policy");
    }
    match selection.target.kind {
        MessageTargetKind::Cli => {
            let session_id = selection
                .target
                .cli_session_id
                .ok_or_else(|| anyhow::anyhow!("CLI worker selection has no exact session id"))?;
            let expected_agent = agent_type_to_db(&selection.target.agent_type);
            let available: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM discussion_sessions \
                 WHERE id = ?1 AND disc_id = ?2 AND agent_type = ?3 \
                   AND status <> 'left')",
                params![session_id, run.discussion_id, expected_agent],
                |row| row.get(0),
            )?;
            if !available {
                bail!("selected CLI session is not available in the principal discussion");
            }
        }
        MessageTargetKind::DiscussionAgent | MessageTargetKind::Agent
            if selection.target.cli_session_id.is_some() =>
        {
            bail!("native worker selection must not carry a CLI session id");
        }
        MessageTargetKind::DiscussionAgent | MessageTargetKind::Agent => {}
    }
    ensure_task_worker_transport_compatible(&selection.target)?;
    validate_task_worker_connection(conn, &selection.target)?;
    Ok((selection, explanation))
}

/// Fail closed before an orchestration worker is persisted or dispatched when
/// its typed identity cannot use the delivery transport associated with its
/// provider. `discussion_agent` is the server-side HTTP/native room path;
/// `agent` is a punctual host CLI process; `cli` is an already joined exact
/// session. Accepting a cross-family pair only defers the failure until the
/// delivery bridge preflight, where watchdog retries cannot repair it.
pub fn ensure_task_worker_transport_compatible(target: &MessageTarget) -> Result<()> {
    let is_http = crate::agents::runner::is_http_chat_agent(&target.agent_type);
    match target.kind {
        MessageTargetKind::DiscussionAgent if !is_http => bail!(
            "incompatible worker transport: host CLI providers must use kind=agent; \
             kind=discussion_agent is reserved for Ollama, LiteLLM and NVIDIA"
        ),
        MessageTargetKind::Agent if is_http => bail!(
            "incompatible worker transport: Ollama, LiteLLM and NVIDIA must use \
             kind=discussion_agent; kind=agent is reserved for host CLI processes"
        ),
        MessageTargetKind::Cli if is_http => {
            bail!("incompatible worker transport: HTTP providers cannot be joined CLI workers")
        }
        MessageTargetKind::Cli if target.cli_session_id.is_none() => {
            bail!("CLI worker selection has no exact session id")
        }
        MessageTargetKind::DiscussionAgent | MessageTargetKind::Agent
            if target.cli_session_id.is_some() =>
        {
            bail!("native worker selection must not carry a CLI session id")
        }
        _ => Ok(()),
    }
}

fn active_execution_counts(conn: &Connection, run: &OrchestrationRun) -> Result<(u32, u32)> {
    let active: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_executions \
         WHERE orchestration_run_id = ?1 AND status NOT IN ('Done', 'Failed', 'Cancelled')",
        [run.id.as_str()],
        |row| row.get(0),
    )?;
    // Deliberately scoped to the principal room, not just this run: two campaigns
    // cannot each believe they own the same CLI concurrency allowance.
    let cli: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_executions \
         WHERE parent_discussion_id = ?1 AND worker_target_kind = 'cli' \
           AND status NOT IN ('Done', 'Failed', 'Cancelled')",
        [run.discussion_id.as_str()],
        |row| row.get(0),
    )?;
    Ok((active as u32, cli as u32))
}

fn run_token_usage(conn: &Connection, run_id: &str) -> Result<u64> {
    let used: i64 = conn.query_row(
        "SELECT COALESCE(SUM(m.tokens_used), 0) \
         FROM task_executions e \
         JOIN messages m ON m.discussion_id = e.sub_discussion_id \
         WHERE e.orchestration_run_id = ?1",
        [run_id],
        |row| row.get(0),
    )?;
    Ok(used.max(0) as u64)
}

/// The durable stop reason journaled and reported when a campaign's token budget
/// is spent (KT-1345).
pub const TOKEN_BUDGET_EXHAUSTED: &str = "token_budget_exhausted";

/// A campaign whose consumed tokens reached its `token_budget`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TokenBudgetStop {
    pub used: u64,
    pub budget: u64,
}

impl TokenBudgetStop {
    pub fn json(&self) -> serde_json::Value {
        serde_json::json!({
            "reason": TOKEN_BUDGET_EXHAUSTED,
            "tokens_used": self.used,
            "token_budget": self.budget,
        })
    }
}

/// `Some` when the run owning `exec_id` has a `token_budget` and the messages of
/// its executions already consumed it. Every additional worker attempt (a
/// correction after `request_changes`, the re-offer of an extended execution, a
/// reassignment) is checked against it, so no round limit, however generous or
/// absent, can keep a correction loop alive past the budget. A run without a
/// `token_budget` (every single-task launch) never stops here.
pub(crate) fn execution_token_budget_stop(
    conn: &Connection,
    exec_id: &str,
) -> Result<Option<TokenBudgetStop>> {
    let budget: Option<i64> = conn
        .query_row(
            "SELECT r.token_budget FROM task_executions e \
             JOIN orchestration_runs r ON r.id = e.orchestration_run_id \
             WHERE e.id = ?1",
            [exec_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(budget) = budget.map(|value| value.max(0) as u64) else {
        return Ok(None);
    };
    let run_id: String = conn.query_row(
        "SELECT orchestration_run_id FROM task_executions WHERE id = ?1",
        [exec_id],
        |row| row.get(0),
    )?;
    let used = run_token_usage(conn, &run_id)?;
    Ok((used >= budget).then_some(TokenBudgetStop { used, budget }))
}

fn candidate_reason(code: &str, detail: impl Into<String>) -> CampaignTaskReason {
    CampaignTaskReason {
        code: code.to_string(),
        detail: detail.into(),
    }
}

/// Ordered, explained selection projection for the principal. Every linked plan
/// entry is returned; `launchable` is true only for the first tasks that fit the
/// remaining campaign slots after every durable policy/scope guard is applied.
pub fn campaign_task_candidates(
    conn: &Connection,
    run_id: &str,
    worker_override: Option<&CampaignWorkerSelection>,
) -> Result<Vec<CampaignTaskCandidate>> {
    let run = get_orchestration_run(conn, run_id)?
        .ok_or_else(|| anyhow::anyhow!("orchestration run not found"))?;
    let plan = crate::db::planning::get_discussion_plan(conn, &run.discussion_id)?;
    let worker = resolve_campaign_worker(conn, &run, worker_override);
    let (active_count, cli_count) = active_execution_counts(conn, &run)?;
    let remaining_slots = run.max_concurrent_executions.saturating_sub(active_count) as usize;
    let used_tokens = run_token_usage(conn, run_id)?;
    let token_exhausted = run.token_budget.is_some_and(|budget| used_tokens >= budget);
    let escalated: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_executions \
         WHERE orchestration_run_id = ?1 AND status = 'Escalated'",
        [run_id],
        |row| row.get(0),
    )?;

    // KT-2354 — a campaign in a project the room lost its code grant on
    // launches nothing there: say so rather than offer a launch refused later.
    let room_project = crate::db::discussions::get_discussion(conn, &run.discussion_id)?
        .and_then(|room| room.project_id);
    let reaches_project = match run.project_id.as_deref() {
        Some(project) => crate::db::discussion_scope::room_runs_workers_on(
            conn,
            &run.discussion_id,
            room_project.as_deref(),
            project,
        )?,
        None => true,
    };

    let mut candidates = Vec::with_capacity(plan.active.len() + plan.later.len());
    for relation in plan.active.iter().chain(plan.later.iter()) {
        let mut reasons = Vec::new();
        if !reaches_project {
            reasons.push(candidate_reason(
                "project_scope",
                "the room no longer holds a code grant on the campaign's project",
            ));
        }
        if run.kind != OrchestrationRunKind::Campaign {
            reasons.push(candidate_reason("not_campaign", "run is not a campaign"));
        }
        if run.control_state != OrchestrationControlState::Running {
            reasons.push(candidate_reason(
                "campaign_not_running",
                format!("campaign is {}", run.control_state.as_str()),
            ));
        }
        if escalated > 0 {
            reasons.push(candidate_reason(
                "human_decision_required",
                "an escalated execution requires a human decision",
            ));
        }
        if relation.placement != PlanningPlacement::Active {
            reasons.push(candidate_reason("later", "task is in the Later section"));
        }
        if relation.task.status != PlanningTaskStatus::Todo {
            reasons.push(candidate_reason(
                "status",
                format!("task status is {:?}, not Todo", relation.task.status),
            ));
        }
        if !relation.active_blockers.is_empty() {
            reasons.push(candidate_reason(
                "active_blockers",
                format!("{} active blocker(s)", relation.active_blockers.len()),
            ));
        }
        // KT-2352 — the task's own projects: the rooms planning it add theirs.
        let task_projects = crate::db::planning::worker_projects_of(conn, &relation.task)?;
        if let Some(project_id) = run.project_id.as_deref() {
            if task_projects.as_slice() != [project_id] {
                reasons.push(candidate_reason(
                    "out_of_scope",
                    "task does not belong exclusively to the campaign project",
                ));
            }
        } else if task_projects.len() != 1 {
            reasons.push(candidate_reason(
                "project_ambiguous",
                "task must belong to exactly one project",
            ));
        } else if room_project.is_some()
            && !crate::db::discussion_scope::room_runs_workers_on(
                conn,
                &run.discussion_id,
                room_project.as_deref(),
                &task_projects[0],
            )?
        {
            // A campaign without a project, in a room that has one, launches
            // only where the room may run a worker.
            reasons.push(candidate_reason(
                "project_scope",
                "the room holds no code grant on the task's project",
            ));
        }
        if let Some(task) = crate::db::planning::get_task(conn, &relation.task.id)? {
            if task.definition_of_done.is_empty() {
                reasons.push(candidate_reason(
                    "missing_definition_of_done",
                    "task has no Definition of Done",
                ));
            }
        }
        if get_active_execution_for_task(conn, &relation.task.id)?.is_some() {
            reasons.push(candidate_reason(
                "already_running",
                "task already has an active execution",
            ));
        }
        if remaining_slots == 0 {
            reasons.push(candidate_reason(
                "concurrency_limit",
                format!(
                    "campaign limit {} is reached",
                    run.max_concurrent_executions
                ),
            ));
        }
        if token_exhausted {
            reasons.push(candidate_reason(
                "token_budget",
                "campaign token budget is exhausted",
            ));
        }
        match &worker {
            Err(error) => reasons.push(candidate_reason("worker_policy", error.to_string())),
            Ok((selection, _))
                if selection.target.kind == MessageTargetKind::Cli
                    && cli_count >= run.max_cli_concurrent_executions =>
            {
                reasons.push(candidate_reason(
                    "cli_concurrency_limit",
                    format!(
                        "principal room CLI limit {} is reached",
                        run.max_cli_concurrent_executions
                    ),
                ));
            }
            Ok(_) => {}
        }
        candidates.push(CampaignTaskCandidate {
            task: relation.task.clone(),
            plan_position: relation.position.max(0) as u32,
            launchable: reasons.is_empty(),
            reasons,
        });
    }

    // Preserve plan order and expose only the tasks that fit the remaining
    // capacity. Later otherwise-valid tasks are explained, never silently skipped.
    let mut admitted = 0usize;
    for candidate in &mut candidates {
        if candidate.launchable {
            if admitted < remaining_slots {
                admitted += 1;
            } else {
                candidate.launchable = false;
                candidate.reasons.push(candidate_reason(
                    "plan_order",
                    "an earlier ready task owns the remaining campaign slot",
                ));
            }
        }
    }
    Ok(candidates)
}

pub fn principal_attention(conn: &Connection, run_id: &str) -> Result<PrincipalAttention> {
    let run = get_orchestration_run(conn, run_id)?
        .ok_or_else(|| anyhow::anyhow!("orchestration run not found"))?;
    let (active_executions, cli_executions) = active_execution_counts(conn, &run)?;
    let awaiting_review: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_executions WHERE orchestration_run_id = ?1 \
         AND status = 'AwaitingReview'",
        [run_id],
        |row| row.get(0),
    )?;
    let awaiting_human: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_executions WHERE orchestration_run_id = ?1 \
         AND (status = 'Escalated' OR (status = 'Blocked' AND \
              COALESCE(blocked_reason_code, '') <> 'awaiting_worker_acceptance') \
              OR (status = 'Approved' AND blocked_reason_code IS NOT NULL))",
        [run_id],
        |row| row.get(0),
    )?;
    let ready_tasks = campaign_task_candidates(conn, run_id, None)?
        .into_iter()
        .filter(|candidate| candidate.launchable)
        .count() as u32;
    let mut actions = Vec::new();
    if awaiting_review > 0 {
        actions.push(format!("review {awaiting_review} delivered execution(s)"));
    }
    if awaiting_human > 0 || run.control_state == OrchestrationControlState::AwaitingHuman {
        actions.push("human decision required before continuing".to_string());
    } else if ready_tasks > 0 {
        actions.push(format!("launch one of {ready_tasks} ready task(s)"));
    } else if active_executions > 0 {
        actions.push("wait for active child executions".to_string());
    } else {
        actions.push("complete the campaign or resolve the reported plan blockers".to_string());
    }
    Ok(PrincipalAttention {
        active_executions,
        cli_executions,
        awaiting_review: awaiting_review as u32,
        awaiting_human: awaiting_human as u32,
        ready_tasks,
        actions,
    })
}

// ─── TaskExecution ───────────────────────────────────────────────────────────

/// The language the orchestrator speaks about an execution: its principal
/// (parent) room's language (KT-1316).
pub(crate) fn execution_room_lang(conn: &Connection, exec_id: &str) -> RoomLang {
    conn.query_row(
        "SELECT d.language FROM task_executions e \
         JOIN discussions d ON d.id = e.parent_discussion_id WHERE e.id = ?1",
        [exec_id],
        |row| row.get::<_, String>(0),
    )
    .map(|code| RoomLang::from_code(&code))
    .unwrap_or_default()
}

fn execution_lookup(
    conn: &Connection,
    reference: &str,
    of: crate::core::uplink::ExecutionOf,
) -> Result<Option<TaskExecution>> {
    use crate::core::uplink::ExecutionOf;
    match of {
        ExecutionOf::ActiveForTask => get_active_execution_for_task(conn, reference),
        ExecutionOf::LatestForTask => get_latest_execution_for_task(conn, reference),
        ExecutionOf::Reference => resolve_task_execution_reference(conn, reference),
    }
}
inventory::submit! { crate::core::uplink::TaskExecutionLookup(execution_lookup) }
inventory::submit! {
    crate::core::uplink::TaskDodAdoption(adopt_task_dod_into_live_executions)
}

/// Resolve an execution id first, then the active or most recent execution of a task.
pub fn resolve_task_execution_reference(
    conn: &Connection,
    reference: &str,
) -> Result<Option<TaskExecution>> {
    if let Some(execution) = get_task_execution(conn, reference)? {
        return Ok(Some(execution));
    }
    let Some(task) = crate::db::planning::get_task(conn, reference)? else {
        return Ok(None);
    };
    if let Some(active) = get_active_execution_for_task(conn, &task.summary.id)? {
        return Ok(Some(active));
    }
    get_latest_execution_for_task(conn, &task.summary.id)
}

pub fn get_task_execution(conn: &Connection, id: &str) -> Result<Option<TaskExecution>> {
    let execution = conn
        .query_row(
            &format!("SELECT {EXEC_COLS} FROM task_executions WHERE id = ?1"),
            params![id],
            row_to_execution,
        )
        .optional()
        .map_err(anyhow::Error::from)?;
    validate_loaded_execution(conn, execution)
}

fn validate_loaded_execution(
    conn: &Connection,
    execution: Option<TaskExecution>,
) -> Result<Option<TaskExecution>> {
    if let Some(execution) = execution.as_ref() {
        validate_worker_connection(conn, execution)?;
    }
    Ok(execution)
}

fn validate_worker_connection(conn: &Connection, execution: &TaskExecution) -> Result<()> {
    let persisted_agent = execution
        .worker_agent_type
        .as_deref()
        .map(agent_type_from_db)
        .transpose()?;
    validate_worker_connection_fields(
        conn,
        persisted_agent.as_ref(),
        execution.worker_connection_id.as_deref(),
    )
}

/// Native HTTP worker configuration is resolved by provider type. A dynamic
/// `Custom` target, in contrast, must retain its external connection pin.
pub(crate) fn validate_task_worker_connection(
    conn: &Connection,
    target: &MessageTarget,
) -> Result<()> {
    validate_worker_connection_fields(
        conn,
        Some(&target.agent_type),
        target.connection_id.as_deref(),
    )
}

fn validate_worker_connection_fields(
    conn: &Connection,
    persisted_agent: Option<&AgentType>,
    raw_connection_id: Option<&str>,
) -> Result<()> {
    let Some(raw_connection_id) = raw_connection_id else {
        if persisted_agent == Some(&AgentType::Custom) {
            bail!("worker connection identifier is required for Custom providers");
        }
        // The public task-worker target returned by `agent_list` identifies an
        // HTTP provider by its typed provider + transport. It intentionally has
        // no internal external-api connection id; the runtime is resolved
        // server-side. A persisted id remains an optional legacy pin and is
        // validated below when one is present.
        return Ok(());
    };
    let connection_id = raw_connection_id.trim();
    if connection_id.is_empty() {
        bail!("worker connection identifier is empty");
    }
    let Some(connection) = crate::db::external_api_connections::get(conn, connection_id)? else {
        bail!("unknown worker connection identifier: {connection_id}");
    };
    // The one typed preset → agent table: a preset it covers cannot be refused
    // here as unknown (KT-2537: `open_router` was).
    let expected =
        crate::db::external_api_connections::target_for_connection(&connection).agent_type;
    let persisted = persisted_agent
        .ok_or_else(|| anyhow::anyhow!("execution connection has no worker_agent_type"))?;
    if *persisted != expected {
        bail!("worker connection does not match persisted provider");
    }
    Ok(())
}

/// The single active (non-terminal) execution for a task, if any. The partial
/// unique index guarantees there is at most one.
pub fn get_active_execution_for_task(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<TaskExecution>> {
    let execution = conn
        .query_row(
            &format!(
                "SELECT {EXEC_COLS} FROM task_executions \
             WHERE task_id = ?1 AND status NOT IN ('Done', 'Failed', 'Cancelled') LIMIT 1"
            ),
            params![task_id],
            row_to_execution,
        )
        .optional()
        .map_err(anyhow::Error::from)?;
    validate_loaded_execution(conn, execution)
}

/// Latest execution for a task, including terminal history. Used by reconnecting
/// agents that retained the Planning reference but lost a transient chat cursor.
pub fn get_latest_execution_for_task(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<TaskExecution>> {
    let execution = conn
        .query_row(
            &format!(
                "SELECT {EXEC_COLS} FROM task_executions \
             WHERE task_id = ?1 ORDER BY created_at DESC, id DESC LIMIT 1"
            ),
            params![task_id],
            row_to_execution,
        )
        .optional()
        .map_err(anyhow::Error::from)?;
    validate_loaded_execution(conn, execution)
}

/// Launch a single task: create the implicit `single_task` OrchestrationRun and
/// its `Pending` TaskExecution atomically (ADR §1). Idempotent — a retry with
/// the same `idempotency_key` returns the existing execution (and its run)
/// without creating a duplicate.
pub fn launch_single_task(
    conn: &Connection,
    input: &LaunchSingleTaskInput,
    actor: &OrchestrationActor,
) -> Result<LaunchOutcome> {
    check_stored_model("worker", input.worker_model.as_deref())?;
    if let Some(scope) = input.worker_scope.as_ref() {
        scope.validate().map_err(anyhow::Error::msg)?;
    }
    in_savepoint(conn, |conn| {
        // Idempotent replay: same task + key returns the existing execution.
        if let Some(key) = input.idempotency_key.as_deref() {
            if let Some(existing) = conn
                .query_row(
                    &format!(
                        "SELECT {EXEC_COLS} FROM task_executions \
                         WHERE task_id = ?1 AND idempotency_key = ?2"
                    ),
                    params![input.task_id, key],
                    row_to_execution,
                )
                .optional()?
            {
                let run = get_orchestration_run(conn, &existing.orchestration_run_id)?
                    .ok_or_else(|| anyhow::anyhow!("run missing for existing execution"))?;
                return Ok(LaunchOutcome {
                    run,
                    execution: existing,
                    deduplicated: true,
                });
            }
        }

        let mut run_input = OrchestrationRunInput::single_task(input.parent_discussion_id.clone());
        run_input.project_id = input.project_id.clone();
        run_input.target_workspace_id = input.target_workspace_id.clone();
        run_input.target_branch = input.target_branch.clone();
        run_input.max_review_rounds = input.max_review_rounds;
        run_input.validations = input.validations.clone();
        run_input.quota_fallback = !input.quota_fallback_agents.is_empty();
        run_input.quota_fallback_agents = input.quota_fallback_agents.clone();
        let run = create_orchestration_run(conn, &run_input)?;

        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            &format!(
                // Trailing checkpoints NULL, NULL = blocked_from_status,
                // interrupted_from_status (a fresh Pending holds no resume target).
                // Then attempt_no = 0 (the initial attempt), the typed worker identity
                // (?14 kind, ?15 exact CLI session) — NULL unless the launch already
                // carries a chosen worker — blocked_reason_code = NULL (a fresh
                // launch is never Blocked), then ?16 is its exact profile.
                "INSERT INTO task_executions ({EXEC_COLS}) VALUES \
                 (?1, ?2, ?3, ?4, NULL, NULL, NULL, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, \
                  NULL, NULL, NULL, NULL, NULL, NULL, ?12, ?13, ?13, NULL, NULL, NULL, \
                  0, ?14, ?15, NULL, ?16, ?17, ?18, ?19)"
            ),
            params![
                id,
                run.id,
                input.task_id,
                input.parent_discussion_id,
                input.base_sha,
                input.child_branch,
                input.worker_agent_type,
                input.worker_model,
                input.worker_model_tier,
                TaskExecutionStatus::Pending.as_str(),
                input.max_review_rounds as i64,
                input.idempotency_key,
                now,
                target_kind_to_db(input.worker_target_kind),
                input.worker_cli_session_id,
                input.worker_profile_id,
                input
                    .worker_scope
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                input
                    .worker_dod_ids
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                input.worker_connection_id,
            ],
        )?;

        if let Some(leader) = &input.leader {
            lead::record_launch(conn, &id, leader)?;
        }

        record_execution_event(
            conn,
            &id,
            "created",
            None,
            Some(TaskExecutionStatus::Pending),
            actor,
            serde_json::json!({
                "task_id": input.task_id,
                "kind": "single_task",
                "worker_dod": launch_dod_snapshot(conn, input)?,
            }),
        )?;

        let execution = get_task_execution(conn, &id)?
            .ok_or_else(|| anyhow::anyhow!("task_execution vanished right after insert"))?;
        Ok(LaunchOutcome {
            run,
            execution,
            deduplicated: false,
        })
    })
}

/// KT-1291 — the `{id, sentence}` of every DoD item the execution is launched
/// against, recorded in its `created` event: the ids alone cannot say WHAT a
/// requirement was once the principal removes it from the task.
fn launch_dod_snapshot(
    conn: &Connection,
    input: &LaunchSingleTaskInput,
) -> Result<serde_json::Value> {
    let Some(ids) = input.worker_dod_ids.as_ref() else {
        return Ok(serde_json::Value::Array(Vec::new()));
    };
    let mut statement = conn.prepare(
        "SELECT id, sentence FROM planning_task_dod_items
          WHERE task_id = ?1 ORDER BY position, id",
    )?;
    let rows = statement
        .query_map(params![input.task_id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(serde_json::Value::Array(
        rows.into_iter()
            .filter(|(id, _)| ids.contains(id))
            .map(|(id, sentence)| serde_json::json!({ "id": id, "sentence": sentence }))
            .collect(),
    ))
}

/// Atomically add one ordered, policy-compliant task to an existing campaign.
/// The candidate projection is recomputed inside the same savepoint as the
/// insert, so two concurrent principals cannot both consume the final slot.
pub fn launch_task_in_run(
    conn: &Connection,
    run_id: &str,
    input: &LaunchSingleTaskInput,
    selection: &CampaignWorkerSelection,
    actor: &OrchestrationActor,
) -> Result<LaunchOutcome> {
    check_stored_model("worker", input.worker_model.as_deref())?;
    check_stored_model("worker", selection.model.as_deref())?;
    if let Some(scope) = input.worker_scope.as_ref() {
        scope.validate().map_err(anyhow::Error::msg)?;
    }
    in_savepoint(conn, |conn| {
        if let Some(key) = input.idempotency_key.as_deref() {
            if let Some(existing) = conn
                .query_row(
                    &format!(
                        "SELECT {EXEC_COLS} FROM task_executions \
                         WHERE task_id = ?1 AND idempotency_key = ?2"
                    ),
                    params![input.task_id, key],
                    row_to_execution,
                )
                .optional()?
            {
                let run = get_orchestration_run(conn, &existing.orchestration_run_id)?
                    .ok_or_else(|| anyhow::anyhow!("run missing for existing execution"))?;
                if run.id != run_id {
                    bail!("idempotency key belongs to another orchestration run");
                }
                return Ok(LaunchOutcome {
                    run,
                    execution: existing,
                    deduplicated: true,
                });
            }
        }

        let run = get_orchestration_run(conn, run_id)?
            .ok_or_else(|| anyhow::anyhow!("orchestration run not found"))?;
        if run.kind != OrchestrationRunKind::Campaign {
            bail!("run is not a campaign");
        }
        if run.control_state != OrchestrationControlState::Running {
            bail!("campaign is {}, not running", run.control_state.as_str());
        }
        if input.parent_discussion_id != run.discussion_id {
            bail!("launch parent discussion is outside the campaign scope");
        }
        let candidates = campaign_task_candidates(conn, run_id, Some(selection))?;
        let candidate = candidates
            .iter()
            .find(|candidate| candidate.task.id == input.task_id)
            .ok_or_else(|| anyhow::anyhow!("task is not linked to the campaign discussion"))?;
        if !candidate.launchable {
            let details = candidate
                .reasons
                .iter()
                .map(|reason| format!("{}: {}", reason.code, reason.detail))
                .collect::<Vec<_>>()
                .join("; ");
            bail!("task is not campaign-launchable: {details}");
        }

        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();
        conn.execute(
            &format!(
                "INSERT INTO task_executions ({EXEC_COLS}) VALUES \
                 (?1, ?2, ?3, ?4, NULL, NULL, NULL, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, \
                  NULL, NULL, NULL, NULL, NULL, NULL, ?12, ?13, ?13, NULL, NULL, NULL, \
                  0, ?14, ?15, NULL, ?16, ?17, ?18, ?19)"
            ),
            params![
                id,
                run.id,
                input.task_id,
                input.parent_discussion_id,
                input.base_sha,
                input.child_branch,
                input.worker_agent_type,
                input.worker_model,
                input.worker_model_tier,
                TaskExecutionStatus::Pending.as_str(),
                input.max_review_rounds as i64,
                input.idempotency_key,
                now,
                target_kind_to_db(input.worker_target_kind),
                input.worker_cli_session_id,
                input.worker_profile_id,
                input
                    .worker_scope
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                input
                    .worker_dod_ids
                    .as_ref()
                    .map(serde_json::to_string)
                    .transpose()?,
                input.worker_connection_id,
            ],
        )?;
        record_execution_event(
            conn,
            &id,
            "created",
            None,
            Some(TaskExecutionStatus::Pending),
            actor,
            serde_json::json!({
                "task_id": input.task_id,
                "kind": "campaign",
                "worker_model": input.worker_model,
                "worker_profile_id": input.worker_profile_id,
                "worker_dod": launch_dod_snapshot(conn, input)?,
            }),
        )?;
        let execution = get_task_execution(conn, &id)?
            .ok_or_else(|| anyhow::anyhow!("campaign execution vanished after insert"))?;
        Ok(LaunchOutcome {
            run,
            execution,
            deduplicated: false,
        })
    })
}

// ─── Provisioning (KT-318) ─────────────────────────────────────────────────
// DB-side primitives for the launch saga in `crate::api::orchestration`. Each
// setter is called by exactly one saga step, after its external effect lands, so a
// crash resumes from the execution row's own columns (never a title/breadcrumb
// search — the reviewer's resume-keyed-by-execution guard).

/// Link the freshly created sub-discussion to its execution.
pub fn set_execution_sub_discussion(
    conn: &Connection,
    exec_id: &str,
    sub_discussion_id: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE task_executions SET sub_discussion_id = ?2, updated_at = ?3 WHERE id = ?1",
        params![exec_id, sub_discussion_id, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

/// Link the managed workspace and its exact Git coordinates to the execution
/// once the worktree HEAD is verified. KT-320 cleanup must never rediscover
/// ownership from a path alone; these are the durable expected branch/base.
pub fn set_execution_workspace(
    conn: &Connection,
    exec_id: &str,
    workspace_id: &str,
    base_sha: &str,
    child_branch: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE task_executions
            SET workspace_id = ?2, base_sha = ?3, child_branch = ?4, updated_at = ?5
          WHERE id = ?1",
        params![
            exec_id,
            workspace_id,
            base_sha,
            child_branch,
            Utc::now().to_rfc3339()
        ],
    )?;
    Ok(())
}

pub fn attach_execution_dispatch(conn: &Connection, exec_id: &str, job_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE task_executions SET dispatch_job_id = ?2, updated_at = ?3 WHERE id = ?1",
        params![exec_id, job_id, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

/// Result of reserving the non-transactional Git commit boundary for a spawned
/// CLI worker. The lease is keyed by the immutable dispatch that launched that
/// process; reassignment refuses while it exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnedCommitLeaseOutcome {
    Acquired {
        lease_id: String,
    },
    /// Git completed for this exact dispatch but its lease deletion did not.
    /// Do not run Git again; the worker can continue to delivery.
    AlreadySettled,
    NotCurrent,
    Busy,
}

/// No commit process from the previous backend can still be live: startup owns
/// the data-directory lock before opening SQLite. Clear crash leftovers before
/// any dispatcher or request handler can observe them.
pub fn recover_spawned_commit_leases_after_restart(conn: &Connection) -> Result<usize> {
    Ok(conn.execute("DELETE FROM task_execution_commit_leases", [])?)
}

pub fn acquire_spawned_commit_lease(
    conn: &Connection,
    exec_id: &str,
    dispatch_job_id: &str,
) -> Result<SpawnedCommitLeaseOutcome> {
    in_savepoint(conn, |conn| {
        let lease_id = Uuid::new_v4().to_string();
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO task_execution_commit_leases \
                 (task_execution_id, dispatch_job_id, lease_id, created_at) \
             SELECT id, ?2, ?3, ?4 FROM task_executions \
              WHERE id = ?1 AND status = 'Working' AND dispatch_job_id = ?2",
            params![exec_id, dispatch_job_id, lease_id, Utc::now().to_rfc3339(),],
        )?;
        if inserted == 1 {
            return Ok(SpawnedCommitLeaseOutcome::Acquired { lease_id });
        }
        let current: Option<SpawnedCommitLeaseContext> = conn
            .query_row(
                "SELECT e.dispatch_job_id, l.dispatch_job_id, l.lease_id, l.settled_at \
                 FROM task_executions e \
                 LEFT JOIN task_execution_commit_leases l ON l.task_execution_id = e.id \
                 WHERE e.id = ?1 AND e.status = 'Working'",
                [exec_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .optional()?;
        Ok(match current {
            Some((current_dispatch, _, _, _)) if current_dispatch != dispatch_job_id => {
                SpawnedCommitLeaseOutcome::NotCurrent
            }
            Some((_, Some(lease_dispatch), _, Some(_))) if lease_dispatch == dispatch_job_id => {
                SpawnedCommitLeaseOutcome::AlreadySettled
            }
            Some((_, Some(lease_dispatch), Some(previous_lease_id), Some(_))) => {
                // A settled lease belongs to a completed Git operation.  If a
                // rework attached a new dispatch before cleanup retried, reap
                // only that old lease and reserve the current dispatch in the
                // same savepoint.
                let reaped = conn.execute(
                    "DELETE FROM task_execution_commit_leases \
                      WHERE task_execution_id = ?1 AND dispatch_job_id = ?2 \
                        AND lease_id = ?3 AND settled_at IS NOT NULL",
                    params![exec_id, lease_dispatch, previous_lease_id],
                )?;
                anyhow::ensure!(
                    reaped == 1,
                    "settled commit lease changed during replacement"
                );
                let acquired = conn.execute(
                    "INSERT INTO task_execution_commit_leases \
                         (task_execution_id, dispatch_job_id, lease_id, created_at) \
                     SELECT id, ?2, ?3, ?4 FROM task_executions \
                      WHERE id = ?1 AND status = 'Working' AND dispatch_job_id = ?2",
                    params![exec_id, dispatch_job_id, lease_id, Utc::now().to_rfc3339()],
                )?;
                anyhow::ensure!(
                    acquired == 1,
                    "current dispatch changed during commit lease replacement"
                );
                SpawnedCommitLeaseOutcome::Acquired { lease_id }
            }
            Some((_, _, _, None)) => SpawnedCommitLeaseOutcome::Busy,
            _ => SpawnedCommitLeaseOutcome::NotCurrent,
        })
    })
}

/// Record that Git has returned successfully before attempting the best-effort
/// lease deletion. This is the only state a reassignment may reclaim: no Git
/// process remains live once this write is committed.
pub fn settle_spawned_commit_lease(
    conn: &Connection,
    exec_id: &str,
    dispatch_job_id: &str,
    lease_id: &str,
) -> Result<bool> {
    let updated = conn.execute(
        "UPDATE task_execution_commit_leases SET settled_at = ?4 \
          WHERE task_execution_id = ?1 AND dispatch_job_id = ?2 AND lease_id = ?3 \
            AND settled_at IS NULL",
        params![exec_id, dispatch_job_id, lease_id, Utc::now().to_rfc3339()],
    )?;
    Ok(updated == 1)
}

pub fn release_spawned_commit_lease(
    conn: &Connection,
    exec_id: &str,
    dispatch_job_id: &str,
    lease_id: &str,
) -> Result<bool> {
    let deleted = conn.execute(
        "DELETE FROM task_execution_commit_leases \
          WHERE task_execution_id = ?1 AND dispatch_job_id = ?2 AND lease_id = ?3",
        params![exec_id, dispatch_job_id, lease_id],
    )?;
    Ok(deleted == 1)
}

pub fn get_execution_for_dispatch(
    conn: &Connection,
    dispatch_job_id: &str,
) -> Result<Option<TaskExecution>> {
    let execution_id: Option<String> = conn
        .query_row(
            "SELECT id FROM task_executions WHERE dispatch_job_id = ?1 LIMIT 1",
            [dispatch_job_id],
            |row| row.get(0),
        )
        .optional()?;
    execution_id
        .as_deref()
        .map(|id| get_task_execution(conn, id))
        .transpose()
        .map(Option::flatten)
}

/// KT-1782 — the dispatch of the `Working` execution a room hosts: what a stop
/// of that room, which names no dispatch, may have left without a worker.
pub fn working_worker_dispatch_of_room(
    conn: &Connection,
    sub_discussion_id: &str,
) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT dispatch_job_id FROM task_executions \
              WHERE sub_discussion_id = ?1 AND status = ?2 \
                AND dispatch_job_id IS NOT NULL LIMIT 1",
            params![sub_discussion_id, TaskExecutionStatus::Working.as_str()],
            |row| row.get(0),
        )
        .optional()?)
}

/// Record the model the worker's runtime reported serving. Only the
/// execution's current dispatch may write it, so a stale run cannot relabel a
/// reassigned worker. Returns whether it landed.
pub fn record_worker_served_model(
    conn: &Connection,
    execution_id: &str,
    dispatch_job_id: &str,
    model: &str,
) -> Result<bool> {
    let affected = conn.execute(
        "UPDATE task_executions SET worker_served_model = ?3 \
         WHERE id = ?1 AND dispatch_job_id = ?2",
        params![execution_id, dispatch_job_id, model],
    )?;
    Ok(affected > 0)
}

/// What a worker session cost, as the priced reply says (KT-894): a figure, or
/// the reason there is none.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkerSessionCost {
    pub usd: Option<f64>,
    pub unknown_reason: Option<String>,
}

/// Record a CLI session the worker started, and optionally what it cost. Only
/// the execution's current dispatch may write, so a stale run cannot add a
/// session to a reassigned worker (same rule as the served model). Idempotent
/// per (dispatch, session): the poll that names the session and the end of the
/// turn that prices it may land in either order, and neither erases the other.
/// Returns whether the session belongs to the execution's current dispatch.
pub fn record_worker_cli_session(
    conn: &Connection,
    execution_id: &str,
    dispatch_job_id: &str,
    agent_type: &str,
    session_id: &str,
    cost: Option<&WorkerSessionCost>,
) -> Result<bool> {
    in_savepoint(conn, |conn| {
        conn.execute(
            "INSERT OR IGNORE INTO task_execution_worker_sessions \
                 (dispatch_job_id, session_id, task_execution_id, attempt_no, agent_type, created_at) \
             SELECT ?2, ?4, id, attempt_no, ?3, ?5 FROM task_executions \
              WHERE id = ?1 AND dispatch_job_id = ?2",
            params![
                execution_id,
                dispatch_job_id,
                agent_type,
                session_id,
                Utc::now().to_rfc3339()
            ],
        )?;
        if let Some(cost) = cost {
            conn.execute(
                "UPDATE task_execution_worker_sessions \
                    SET cost_usd = ?4, cost_unknown_reason = ?5 \
                  WHERE task_execution_id = ?1 AND dispatch_job_id = ?2 AND session_id = ?3",
                params![
                    execution_id,
                    dispatch_job_id,
                    session_id,
                    cost.usd,
                    cost.unknown_reason
                ],
            )?;
        }
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_execution_worker_sessions \
              WHERE task_execution_id = ?1 AND dispatch_job_id = ?2 AND session_id = ?3)",
            params![execution_id, dispatch_job_id, session_id],
            |row| row.get(0),
        )?;
        Ok(exists)
    })
}

/// Every CLI session the execution's workers ran, oldest first.
pub fn list_worker_cli_sessions(
    conn: &Connection,
    execution_id: &str,
) -> Result<Vec<crate::models::TaskExecutionWorkerSession>> {
    let mut statement = conn.prepare(
        "SELECT attempt_no, dispatch_job_id, agent_type, session_id, cost_usd, \
                cost_unknown_reason, created_at \
           FROM task_execution_worker_sessions \
          WHERE task_execution_id = ?1 \
          ORDER BY created_at, rowid",
    )?;
    let rows = statement.query_map([execution_id], |row| {
        Ok(crate::models::TaskExecutionWorkerSession {
            attempt_no: row.get::<_, i64>(0)?.max(0) as u32,
            dispatch_job_id: row.get(1)?,
            agent_type: row.get(2)?,
            session_id: row.get(3)?,
            cost_usd: row.get(4)?,
            cost_unknown_reason: row.get(5)?,
            started_at: parse_dt(row.get(6)?),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn get_worker_served_model(conn: &Connection, execution_id: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT worker_served_model FROM task_executions WHERE id = ?1",
            [execution_id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Persist one bounded, payload-free HTTP provider trace for a native worker
/// dispatch. Re-finalizing the same dispatch replaces its trace; a later
/// rework has a different dispatch id and therefore remains a separate journal
/// event on the same execution.
pub fn record_http_turn_telemetry_for_dispatch(
    conn: &Connection,
    dispatch_job_id: &str,
    turns: &[crate::models::TaskExecutionHttpTurnUsage],
) -> Result<Option<String>> {
    if turns.is_empty() {
        return Ok(None);
    }
    in_savepoint(conn, |conn| {
        let Some(execution) = get_execution_for_dispatch(conn, dispatch_job_id)? else {
            return Ok(None);
        };
        conn.execute(
            "DELETE FROM task_execution_events
              WHERE task_execution_id = ?1
                AND action = 'http_turn_telemetry'
                AND actor_session_id = ?2",
            params![execution.id, dispatch_job_id],
        )?;
        record_execution_event(
            conn,
            &execution.id,
            "http_turn_telemetry",
            Some(execution.status),
            Some(execution.status),
            &OrchestrationActor {
                kind: PlanningActorKind::Backend,
                id: Some("http-agent-runner".to_string()),
                session_id: Some(dispatch_job_id.to_string()),
                source_message_id: None,
                token_declared: false,
            },
            serde_json::json!({"version": 1, "turns": turns}),
        )?;
        Ok(Some(execution.id))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndeliveredDispatchInterruption {
    pub execution_id: String,
    pub parent_discussion_id: String,
    pub task_id: String,
    /// KT-1402 — why the worker's last `task_exec_deliver` was refused, when it
    /// was: the real cause behind a worker that "ended without delivery".
    pub delivery_refusal: Option<String>,
    /// KT-2115 item 29 — how many times in a row the worker has now ended
    /// without delivering, this end included (see [`undelivered_ends_in_a_row`]).
    pub undelivered_in_a_row: u32,
}

/// KT-2115 item 29 — the worker's own undelivered ends since its last delivery or
/// reassignment: stops by a person or by Kronn, and launches that never started, are not its.
pub fn undelivered_ends_in_a_row(conn: &Connection, exec_id: &str) -> Result<u32> {
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM task_execution_events e \
         WHERE e.task_execution_id = ?1 AND e.action = 'transition' \
           AND e.to_status = 'Interrupted' \
           AND (json_extract(e.changes_json, '$.reason') \
                    LIKE 'worker\\_completed\\_without\\_delivery%' ESCAPE '\\' \
                OR json_extract(e.changes_json, '$.reason') \
                    LIKE 'worker\\_failed\\_without\\_delivery%' ESCAPE '\\') \
           AND NOT EXISTS (SELECT 1 FROM agent_dispatch_jobs j \
                           WHERE j.id = json_extract(e.changes_json, '$.dispatch_job_id') \
                             AND j.failure_kind IN ('launch_refused', 'launch_unavailable', ?2)) \
           AND e.rowid > COALESCE((SELECT MAX(rowid) FROM task_execution_events \
                                    WHERE task_execution_id = ?1 \
                                      AND (to_status = 'AwaitingReview' \
                                           OR action = 'worker_reassigned')), 0)",
        params![
            exec_id,
            crate::core::orchestration_messages::PREVIOUS_WORKER_SESSION_ALIVE
        ],
        |row| row.get(0),
    )?)
}

/// A native worker process may finish or fail without calling `task_exec_deliver`
/// (for example after forced synthesis, a self-reported blocker, or a provider
/// crash). Its dispatch is terminal at that point, so leaving the linked
/// business execution in `Working` creates a zombie with no process capable of
/// delivering it. Atomically checkpoint that case as `Interrupted` and park it
/// for the principal. A raced delivery has already moved to `AwaitingReview`
/// and is deliberately left untouched.
pub fn interrupt_undelivered_execution_for_dispatch(
    conn: &Connection,
    dispatch_job_id: &str,
    reason: &str,
    actor: &OrchestrationActor,
) -> Result<Option<UndeliveredDispatchInterruption>> {
    in_savepoint(conn, |conn| {
        let Some(execution) = get_execution_for_dispatch(conn, dispatch_job_id)? else {
            return Ok(None);
        };
        if execution.status != TaskExecutionStatus::Working {
            return Ok(None);
        }
        let delivery_refusal = latest_delivery_refusal(conn, &execution.id)?;
        // The reason keeps its leading code (readers match on the prefix) and
        // carries the refusal the worker could not get past.
        let reason = match delivery_refusal.as_deref() {
            Some(refusal) => format!("{reason}: last task_exec_deliver was refused: {refusal}"),
            None => reason.to_string(),
        };
        let reason = reason.as_str();
        if !transition_execution(
            conn,
            &execution.id,
            TaskExecutionStatus::Interrupted,
            actor,
            serde_json::json!({
                "reason": reason,
                "dispatch_job_id": dispatch_job_id,
                "delivery_refusal": delivery_refusal,
            }),
        )? {
            return Ok(None);
        }
        // KT-1540 — the parked decision is waiting to be applied, not already
        // consumed: `pending = 1` lets the principal (or `/resume`) wake this same
        // worker once, which is what its worktree, child room and history are kept
        // for. Written `pending = 0` it made the first resume answer « recovery
        // decision was already consumed ».
        let now = Utc::now().to_rfc3339();
        conn.execute(
            "INSERT INTO task_execution_recovery (
                 task_execution_id, recovery_action, recovery_reason, last_activity_at,
                 human_wait_started_at, assignment_generation, pending, updated_at
             ) VALUES (?1, 'resume_worker', ?2, ?3, ?3, 0, 1, ?3)
             ON CONFLICT(task_execution_id) DO UPDATE SET
                recovery_action = 'resume_worker', recovery_reason = excluded.recovery_reason,
                 activity_deadline_at = NULL, review_deadline_at = NULL,
                 total_deadline_at = NULL, human_wait_started_at = excluded.human_wait_started_at,
                 pending = 1, updated_at = excluded.updated_at",
            params![execution.id, reason, now],
        )?;
        let undelivered_in_a_row = undelivered_ends_in_a_row(conn, &execution.id)?;
        Ok(Some(UndeliveredDispatchInterruption {
            execution_id: execution.id,
            parent_discussion_id: execution.parent_discussion_id,
            task_id: execution.task_id,
            delivery_refusal,
            undelivered_in_a_row,
        }))
    })
}

/// KT-2037 — recovery reason of a worker Kronn stopped at the run time limit.
pub const WORKER_TIMED_OUT_REASON: &str = "worker_timed_out_without_delivery";

/// KT-2107 — recovery reason of a worker Kronn stopped for lack of output.
pub const WORKER_INACTIVE_REASON: &str = "worker_inactive_without_delivery";

/// KT-2118 — recovery reason of a worker whose dead dispatch the watchdog escalated.
pub const WORKER_STALLED_REASON: &str = "worker_stalled_without_delivery";

/// KT-2118 — the same, escalated with processes Kronn could not stop: they hold
/// any relaunch until they are gone.
pub const WORKER_STALLED_PROCESSES_LEFT_REASON: &str =
    "worker_stalled_without_delivery: processes left";

/// KT-1777 — recovery reason of a worker whose provider was unreachable. The
/// execution is parked on it and resumes without a reassign reason, once the
/// provider answers again.
pub const WORKER_NETWORK_OUTAGE_REASON: &str = "network_outage";

/// Whether a recovery reason is the one [`interrupt_undelivered_execution_for_dispatch`]
/// writes: the worker's turn ended (by itself, or stopped) and no delivery came
/// out of it.
pub fn is_undelivered_worker_reason(reason: &str) -> bool {
    reason.starts_with("worker_completed_without_delivery")
        || reason.starts_with("worker_failed_without_delivery")
        || reason.starts_with("worker_stopped_without_delivery")
        || reason.starts_with(WORKER_TIMED_OUT_REASON)
        || reason.starts_with(WORKER_INACTIVE_REASON)
        || reason.starts_with(WORKER_STALLED_REASON)
        || reason.starts_with(WORKER_NETWORK_OUTAGE_REASON)
}

/// KT-1777 — an execution parked for a network outage whose resume is pending.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkOutageParked {
    pub execution_id: String,
    pub parent_discussion_id: String,
    /// The provider the worker ran on: where its reachability is probed.
    pub worker_agent_type: Option<String>,
    pub task_reference: Option<String>,
}

/// KT-1777 — the executions parked for a network outage whose worker resume is
/// still pending, in their original order.
pub fn list_network_outage_parked(conn: &Connection) -> Result<Vec<NetworkOutageParked>> {
    let mut statement = conn.prepare(
        "SELECT e.id, e.parent_discussion_id, e.worker_agent_type, t.task_number \
         FROM task_executions e \
         JOIN task_execution_recovery r ON r.task_execution_id = e.id \
         LEFT JOIN planning_tasks t ON t.id = e.task_id \
         WHERE e.status = 'Interrupted' AND r.pending = 1 \
           AND r.recovery_action = 'resume_worker' \
           AND r.recovery_reason LIKE 'network_outage%' \
         ORDER BY e.created_at, e.id",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok(NetworkOutageParked {
                execution_id: row.get(0)?,
                parent_discussion_id: row.get(1)?,
                worker_agent_type: row.get(2)?,
                task_reference: row
                    .get::<_, Option<i64>>(3)?
                    .map(|number| format!("KT-{number}")),
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// KT-1777 — journal action of a worker Kronn stopped for a confirmed outage.
pub const NETWORK_OUTAGE_STOP_EVENT: &str = "network_outage_stop";

/// KT-1777 — journals that Kronn stopped the worker of `dispatch_job_id` because
/// its CLI reported its provider unreachable and the probe agreed. A dispatch
/// that is no execution's worker records nothing.
pub fn record_network_outage_stop(
    conn: &Connection,
    dispatch_job_id: &str,
    report: &str,
) -> Result<()> {
    let Some(execution) = get_execution_for_dispatch(conn, dispatch_job_id)? else {
        return Ok(());
    };
    record_execution_event(
        conn,
        &execution.id,
        NETWORK_OUTAGE_STOP_EVENT,
        Some(execution.status),
        Some(execution.status),
        &OrchestrationActor {
            kind: crate::models::PlanningActorKind::Backend,
            id: Some("orchestrator".to_string()),
            session_id: None,
            source_message_id: None,
            token_declared: false,
        },
        serde_json::json!({ "dispatch_job_id": dispatch_job_id, "report": report }),
    )
}

/// KT-1777 — the CLI report of the outage stop recorded for this claim of
/// `dispatch_job_id`, if Kronn stopped it for one.
pub fn network_outage_stop_of_dispatch(
    conn: &Connection,
    dispatch_job_id: &str,
) -> Result<Option<String>> {
    // Both stamps are `to_rfc3339()` of UTC: their string order is time order.
    let report: Option<Option<String>> = conn
        .query_row(
            "SELECT json_extract(e.changes_json, '$.report') FROM task_execution_events e \
             JOIN agent_dispatch_jobs j \
               ON j.id = json_extract(e.changes_json, '$.dispatch_job_id') \
             WHERE j.id = ?1 AND e.action = ?2 AND e.created_at >= j.claimed_at \
             ORDER BY e.created_at DESC, e.rowid DESC LIMIT 1",
            rusqlite::params![dispatch_job_id, NETWORK_OUTAGE_STOP_EVENT],
            |row| row.get(0),
        )
        .optional()?;
    Ok(report.map(Option::unwrap_or_default))
}

/// KT-1540 — a message posted in the child room of an `Interrupted`,
/// undelivered execution wakes its worker with a NEW dispatch. That dispatch is
/// not the one the execution points at, so the worker got neither the delivery
/// capability nor any word on why: it worked, then could not deliver.
///
/// Waking the worker is the resume the parked decision was waiting for, so the
/// woken dispatch adopts it: the execution goes back to `Working` on this
/// dispatch and the decision is consumed, exactly as `/resume` does. Only the
/// execution's own worker provider adopts it, only while the parked decision is
/// pending, and only once — a second dispatch finds the execution `Working` with
/// a consumed decision and adopts nothing.
///
/// Returns whether this dispatch became the execution's worker dispatch.
pub fn adopt_woken_dispatch_for_interrupted_worker(
    conn: &Connection,
    discussion_id: &str,
    agent_type: &str,
    dispatch_job_id: &str,
) -> Result<bool> {
    in_savepoint(conn, |conn| {
        let Some(execution) = get_execution_for_sub_discussion(conn, discussion_id)? else {
            return Ok(false);
        };
        if execution.status != TaskExecutionStatus::Interrupted
            || matches!(
                execution.worker_target_kind,
                None | Some(MessageTargetKind::Cli)
            )
            || execution.worker_agent_type.as_deref() != Some(agent_type)
        {
            return Ok(false);
        }
        let parked = get_execution_recovery(conn, &execution.id)?.is_some_and(|recovery| {
            recovery.pending
                && recovery.recovery_action == ExecutionRecoveryAction::ResumeWorker
                && is_undelivered_worker_reason(&recovery.recovery_reason)
        });
        let in_room = super::agent_dispatch::get(conn, dispatch_job_id)?
            .is_some_and(|job| job.discussion_id == discussion_id);
        if !parked || !in_room {
            return Ok(false);
        }
        if !transition_execution(
            conn,
            &execution.id,
            TaskExecutionStatus::Working,
            &OrchestrationActor {
                kind: PlanningActorKind::Backend,
                id: Some("orchestrator".into()),
                session_id: None,
                source_message_id: None,
                token_declared: false,
            },
            serde_json::json!({
                "recovery": "worker_woken_in_room",
                "dispatch_job_id": dispatch_job_id,
            }),
        )? {
            return Ok(false);
        }
        attach_execution_dispatch(conn, &execution.id, dispatch_job_id)?;
        clear_execution_recovery(conn, &execution.id, "worker_woken_in_room")?;
        Ok(true)
    })
}

/// Turn a hard provider quota into an explicit human checkpoint. There is no
/// automatic retry here: the same exhausted account would only burn another
/// call. Provider fallback, when configured, is selected by KT-321 upstream.
///
/// `reset_at` is the reset instant the provider's own refusal announced, when
/// it gave one (KT-838). It is kept only so a human can be told when to
/// re-arm. Once it has passed, the watchdog returns the execution to the same
/// provider by itself (KT-1564, [`executions_past_quota_reset`]).
pub fn escalate_execution_for_dispatch_quota(
    conn: &Connection,
    dispatch_job_id: &str,
    provider: &str,
    reset_at: Option<DateTime<Utc>>,
) -> Result<Option<(String, String)>> {
    let Some(execution) = get_execution_for_dispatch(conn, dispatch_job_id)? else {
        return Ok(None);
    };
    if execution.status.is_terminal() {
        return Ok(Some((execution.id, execution.parent_discussion_id)));
    }
    if execution.status != TaskExecutionStatus::Escalated {
        transition_execution(
            conn,
            &execution.id,
            TaskExecutionStatus::Escalated,
            &OrchestrationActor {
                kind: PlanningActorKind::System,
                id: Some("provider-quota-guard".into()),
                session_id: None,
                source_message_id: None,
                token_declared: false,
            },
            serde_json::json!({
                "failure_kind": "quota_exhausted",
                "provider": provider,
                "dispatch_job_id": dispatch_job_id,
            }),
        )?;
    }
    let transaction = conn.unchecked_transaction()?;
    // A refusal that names no reset keeps the previous announcement only while
    // it is still ahead of us: the same outage is then still running, whereas a
    // passed one belongs to an outage that is over.
    let previous_reset: Option<String> = transaction
        .query_row(
            "SELECT reset_at FROM provider_quota_generations WHERE provider = ?1",
            [provider],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let now_stamp = quota_reset_stamp(Utc::now());
    let reset_at = reset_at
        .map(quota_reset_stamp)
        .or_else(|| previous_reset.filter(|previous| *previous > now_stamp));
    transaction.execute(
        "INSERT INTO provider_quota_generations (provider, latest_generation, reset_at) \
         VALUES (?1, 1, ?2) \
         ON CONFLICT(provider) DO UPDATE SET latest_generation = latest_generation + 1, \
             reset_at = excluded.reset_at",
        params![provider, reset_at],
    )?;
    let generation: i64 = transaction.query_row(
        "SELECT latest_generation FROM provider_quota_generations WHERE provider = ?1",
        [provider],
        |row| row.get(0),
    )?;
    let now = Utc::now().to_rfc3339();
    transaction.execute(
        "INSERT INTO task_execution_recovery (
             task_execution_id, recovery_action, recovery_reason, last_activity_at,
             assignment_generation, watchdog_redispatches, human_wait_started_at,
             pending, updated_at, quota_signal_generation
         ) VALUES (?1, 'await_human', ?2, ?3, 0, 0, ?3, 0, ?3, ?4)
         ON CONFLICT(task_execution_id) DO UPDATE SET
             recovery_action = 'await_human', recovery_reason = excluded.recovery_reason,
             activity_deadline_at = NULL, review_deadline_at = NULL,
             total_deadline_at = NULL, human_wait_started_at = ?3,
             pending = 0, updated_at = ?3,
             quota_signal_generation = excluded.quota_signal_generation",
        params![
            execution.id,
            format!("quota_exhausted:{provider}"),
            now,
            generation
        ],
    )?;
    transaction.commit()?;
    Ok(Some((execution.id, execution.parent_discussion_id)))
}

/// KT-515 — the honest availability signal for `agent_list`, launch preflight
/// and reassignment. True when `provider` (the [`agent_type_to_db`] form, e.g.
/// `"Codex"`) still has an execution sitting in `Escalated` with the exact
/// `quota_exhausted:<provider>` marker written by
/// [`escalate_execution_for_dispatch_quota`]. `Escalated` is also reached by
/// unrelated watchdog timeouts, so the marker (not the bare status) is what
/// proves this is a real quota rejection: a transient timeout/transport error
/// never writes that exact reason, so it never trips this check — Kronn does
/// not confuse "could not reach the provider this time" with "the account
/// quota is spent". The flag clears only on real evidence: reassigning the
/// escalated execution moves it out of `Escalated` (see
/// `reassign_execution_worker` + the `Escalated -> Working` transition in
/// `reassign_native_execution`), as does cancelling or otherwise completing
/// it — or, since KT-1564, when the reset instant the provider itself announced
/// has passed. Kronn never invents a schedule for a refusal that gave none.
///
/// `exclude_exec_id` keeps an execution from being refused by its own
/// still-open row; a fresh `agent_list`/launch preflight for any other task
/// passes `None` and sees every open escalation for the provider. Retrying the
/// provider that raised the escalation does not go through this refusal at
/// all: reassigning the execution to the same provider is itself the human's
/// "quota is back" signal and re-arms the whole generation (KT-838, see
/// [`is_quota_retry_on_same_provider`]).
pub fn provider_has_open_quota_exhaustion(
    conn: &Connection,
    provider: &str,
    exclude_exec_id: Option<&str>,
) -> Result<bool> {
    provider_has_open_quota_exhaustion_at(conn, provider, exclude_exec_id, Utc::now())
}

/// [`provider_has_open_quota_exhaustion`] at an explicit instant. An
/// escalation stops counting once the reset the provider announced has passed
/// (KT-1564): the outage is over, whatever happened to the escalated row.
pub(crate) fn provider_has_open_quota_exhaustion_at(
    conn: &Connection,
    provider: &str,
    exclude_exec_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<bool> {
    let marker = format!("quota_exhausted:{provider}");
    conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM task_execution_recovery r
             JOIN task_executions e ON e.id = r.task_execution_id
             JOIN planning_tasks t ON t.id = e.task_id
             WHERE e.worker_agent_type = ?1
               AND r.recovery_reason = ?2
               AND e.status = 'Escalated'
               AND t.status NOT IN ('done', 'archived')
               AND r.quota_signal_generation > COALESCE(
                   (SELECT acknowledged_generation FROM provider_quota_rearms WHERE provider = ?1),
                   0
               )
               AND (?3 IS NULL OR e.id <> ?3)
               AND COALESCE(
                   (SELECT reset_at FROM provider_quota_generations WHERE provider = ?1),
                   ?5
               ) > ?4
         )",
        params![
            provider,
            marker,
            exclude_exec_id,
            quota_reset_stamp(now),
            QUOTA_RESET_UNANNOUNCED
        ],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

/// KT-1564 — a refusal that a provider fallback walks away from. The fallback
/// leaves no `Escalated` row behind, so without this the provider's refusal (and
/// the reset it announced) would be forgotten the moment the execution moved on,
/// and a later fallback could walk straight back into the exhausted account.
/// Only the announced reset is written: it never bumps the generation a human
/// re-arm acknowledges, and a refusal that announced nothing keeps the previous
/// announcement only while it is still ahead (same rule as the escalation).
pub fn note_provider_quota_refusal(
    conn: &Connection,
    provider: &str,
    announced_reset: Option<DateTime<Utc>>,
) -> Result<()> {
    let now_stamp = quota_reset_stamp(Utc::now());
    let reset_at = match announced_reset {
        Some(reset) => Some(quota_reset_stamp(reset)),
        None => provider_quota_reset_at(conn, provider)?.filter(|reset| *reset > now_stamp),
    };
    conn.execute(
        "INSERT INTO provider_quota_generations (provider, latest_generation, reset_at) \
         VALUES (?1, 0, ?2) \
         ON CONFLICT(provider) DO UPDATE SET reset_at = excluded.reset_at",
        params![provider, reset_at],
    )?;
    Ok(())
}

/// KT-1564 — true while `provider` must not be handed a fallback: it still has
/// an open quota escalation, or a refusal announced a reset that is still ahead.
/// A refusal that announced nothing and left no escalation is not guessed at.
pub fn provider_quota_unavailable_at(
    conn: &Connection,
    provider: &str,
    exclude_exec_id: Option<&str>,
    now: DateTime<Utc>,
) -> Result<bool> {
    if provider_has_open_quota_exhaustion_at(conn, provider, exclude_exec_id, now)? {
        return Ok(true);
    }
    Ok(
        provider_quota_reset_at(conn, provider)?
            .is_some_and(|reset| reset > quota_reset_stamp(now)),
    )
}

/// Sorts after every real reset stamp: a refusal that announced no reset never
/// expires on its own (KT-593 — Kronn does not guess a provider's schedule).
const QUOTA_RESET_UNANNOUNCED: &str = "9999-12-31T23:59:59Z";

/// KT-1564 — executions parked `Escalated` by a quota refusal whose provider
/// announced a reset instant that has now passed. Each one is still on the
/// provider (and tier, model, profile) that was refused: the escalation never
/// moves the assignment, so returning there is a same-provider retry that needs
/// no human and no other provider. A refusal that announced nothing is never
/// listed — only a person can say the quota is back then. Nor is an execution
/// of a paused, human-gated or finished run.
pub fn executions_past_quota_reset(conn: &Connection, now: DateTime<Utc>) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT e.id
         FROM task_execution_recovery r
         JOIN task_executions e ON e.id = r.task_execution_id
         JOIN planning_tasks t ON t.id = e.task_id
         JOIN provider_quota_generations g ON g.provider = e.worker_agent_type
         WHERE e.status = 'Escalated'
           AND r.recovery_action = 'await_human'
           AND r.recovery_reason = 'quota_exhausted:' || e.worker_agent_type
           AND COALESCE(e.worker_target_kind, '') <> 'cli'
           AND g.reset_at IS NOT NULL
           AND g.reset_at <= ?1
           AND t.status NOT IN ('done', 'archived')
           AND {RUN_ALLOWS_RESTART_SQL}
         ORDER BY r.updated_at ASC, e.id ASC"
    ))?;
    let ids = stmt
        .query_map([quota_reset_stamp(now)], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

/// An execution parked `Escalated` on its worker's provider quota with no
/// announced reset, waiting for the provider to answer again (KT-1664).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnannouncedQuotaEscalation {
    pub execution_id: String,
    /// The refused provider, in the [`agent_type_to_db`] form.
    pub provider: String,
    /// The project the run works in, where a provider probe may start.
    pub project_path: Option<String>,
}

/// KT-1664 — executions parked `Escalated` by a quota refusal that announced
/// no reset, so [`executions_past_quota_reset`] never lists them and only a
/// person would say the quota is back. The provider re-check of KT-1657 asks
/// instead. Same guards as the reset sweep: the exact `quota_exhausted:<worker>`
/// escalation (a worker the owner changed, an escalation opened on purpose or
/// for another cause never matches), a native worker, a task still open and a
/// run that is neither paused, human-gated nor finished.
pub fn executions_escalated_on_unannounced_quota(
    conn: &Connection,
) -> Result<Vec<UnannouncedQuotaEscalation>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT e.id, e.worker_agent_type, p.path
         FROM task_execution_recovery r
         JOIN task_executions e ON e.id = r.task_execution_id
         JOIN planning_tasks t ON t.id = e.task_id
         LEFT JOIN orchestration_runs o ON o.id = e.orchestration_run_id
         LEFT JOIN projects p ON p.id = o.project_id
         LEFT JOIN provider_quota_generations g ON g.provider = e.worker_agent_type
         WHERE e.status = 'Escalated'
           AND r.recovery_action = 'await_human'
           AND r.recovery_reason = 'quota_exhausted:' || e.worker_agent_type
           AND COALESCE(e.worker_target_kind, '') <> 'cli'
           AND g.reset_at IS NULL
           AND t.status NOT IN ('done', 'archived')
           AND {RUN_ALLOWS_RESTART_SQL}
         ORDER BY r.updated_at ASC, e.id ASC"
    ))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(UnannouncedQuotaEscalation {
                execution_id: row.get(0)?,
                provider: row.get(1)?,
                project_path: row.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// Re-checked inside the reassignment transaction, right before the provider
/// re-check hands an execution back its worker (KT-1664): it must still be
/// parked on that very provider's quota with the run running, and no newer
/// refusal may have announced a reset still ahead.
pub fn ensure_probed_quota_return_still_parked(
    conn: &Connection,
    exec_id: &str,
    provider: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let allowed: bool = conn.query_row(
        &format!("SELECT {RUN_ALLOWS_RESTART_SQL} FROM task_executions e WHERE e.id = ?1"),
        [exec_id],
        |row| row.get(0),
    )?;
    if !allowed {
        bail!("quota return skipped: the campaign or run is not running");
    }
    let parked: bool = conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM task_execution_recovery r
             JOIN task_executions e ON e.id = r.task_execution_id
             WHERE e.id = ?1
               AND e.status = 'Escalated'
               AND e.worker_agent_type = ?2
               AND r.recovery_action = 'await_human'
               AND r.recovery_reason = ?3
         )",
        params![exec_id, provider, format!("quota_exhausted:{provider}")],
        |row| row.get(0),
    )?;
    if !parked {
        bail!("quota return skipped: the execution is no longer parked on its provider's quota");
    }
    if provider_quota_reset_at(conn, provider)?.is_some_and(|reset| reset > quota_reset_stamp(now))
    {
        bail!("quota return skipped: the provider announced a reset that is still ahead");
    }
    Ok(())
}

/// A campaign or run that is paused, waiting on a human, or finished must not
/// have a worker restarted behind its back, whatever the quota clock says.
const RUN_ALLOWS_RESTART_SQL: &str = "EXISTS(SELECT 1 FROM orchestration_runs o \
     WHERE o.id = e.orchestration_run_id \
       AND o.control_state = 'running' AND o.status = 'active')";

/// The worker a quota fallback moved an execution away from (KT-1564).
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaOrigin {
    pub selection: CampaignWorkerSelection,
    pub provider: String,
    /// The reset instant the refusal announced, in the canonical stamp form.
    /// `None`: nothing was announced, so nothing brings the execution back.
    pub reset_at: Option<String>,
}

impl QuotaOrigin {
    pub fn new(selection: CampaignWorkerSelection, reset_at: Option<DateTime<Utc>>) -> Self {
        Self {
            provider: agent_type_to_db(&selection.target.agent_type),
            selection,
            reset_at: reset_at.map(quota_reset_stamp),
        }
    }

    pub fn is_due(&self, now: DateTime<Utc>) -> bool {
        self.reset_at
            .as_deref()
            .is_some_and(|reset| reset <= quota_reset_stamp(now).as_str())
    }

    /// True when `provider` at `tier` is the very worker this origin records:
    /// the execution is back home, whatever the reset clock says. A tier that
    /// was never set is the default tier on both sides.
    pub fn is_worker(&self, provider: &str, tier: Option<ModelTier>) -> bool {
        self.provider == provider
            && self.selection.target.tier.unwrap_or_default() == tier.unwrap_or_default()
    }

    /// [`Self::is_worker`] for the worker an execution currently runs on.
    pub fn is_worker_of(&self, execution: &TaskExecution) -> bool {
        let tier = execution
            .worker_model_tier
            .as_deref()
            .and_then(model_tier_from_db);
        execution
            .worker_agent_type
            .as_deref()
            .is_some_and(|provider| self.is_worker(provider, tier))
    }
}

/// Remember where a quota fallback took the execution from. The caller keeps
/// the first origin across a second fallback (the alternative also ran dry):
/// that one must still lead back to the worker that was originally chosen.
pub fn record_quota_origin(conn: &Connection, exec_id: &str, origin: &QuotaOrigin) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO task_execution_quota_origin \
         (task_execution_id, origin_json, origin_provider, reset_at, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            exec_id,
            serde_json::to_string(&origin.selection)?,
            origin.provider,
            origin.reset_at,
            Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn quota_origin(conn: &Connection, exec_id: &str) -> Result<Option<QuotaOrigin>> {
    conn.query_row(
        "SELECT origin_json, origin_provider, reset_at FROM task_execution_quota_origin \
         WHERE task_execution_id = ?1",
        [exec_id],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        },
    )
    .optional()?
    .map(|(json, provider, reset_at)| {
        Ok(QuotaOrigin {
            selection: serde_json::from_str(&json)?,
            provider,
            reset_at,
        })
    })
    .transpose()
}

/// A person (or the return itself) now owns the assignment: the fallback's
/// memory of where it came from, and of who refused on the way, no longer
/// applies.
pub fn clear_quota_origin(conn: &Connection, exec_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM task_execution_quota_origin WHERE task_execution_id = ?1",
        [exec_id],
    )?;
    conn.execute(
        "DELETE FROM task_execution_quota_refusals WHERE task_execution_id = ?1",
        [exec_id],
    )?;
    Ok(())
}

/// A provider that refused this execution during its current fallback chain,
/// with the reset the refusal announced. `None`: nothing was announced, so the
/// provider stays unavailable until the execution is back on its origin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuotaRefusal {
    pub provider: String,
    pub reset_at: Option<String>,
}

pub fn execution_quota_refusals(conn: &Connection, exec_id: &str) -> Result<Vec<QuotaRefusal>> {
    let mut stmt = conn.prepare(
        "SELECT provider, reset_at FROM task_execution_quota_refusals \
         WHERE task_execution_id = ?1 ORDER BY provider ASC",
    )?;
    let refusals = stmt
        .query_map([exec_id], |row| {
            Ok(QuotaRefusal {
                provider: row.get(0)?,
                reset_at: row.get(1)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(refusals)
}

/// Writes (or refreshes) one refusal of this fallback chain.
pub fn record_execution_quota_refusal(
    conn: &Connection,
    exec_id: &str,
    refusal: &QuotaRefusal,
) -> Result<()> {
    conn.execute(
        "INSERT INTO task_execution_quota_refusals (task_execution_id, provider, reset_at) \
         VALUES (?1, ?2, ?3) \
         ON CONFLICT(task_execution_id, provider) DO UPDATE SET reset_at = excluded.reset_at",
        params![exec_id, refusal.provider, refusal.reset_at],
    )?;
    Ok(())
}

/// Providers a fallback of this execution must not hand it to: each one that
/// already refused it during this chain and whose announced reset (if any) is
/// still ahead. A refusal that announced nothing holds until the chain ends.
pub fn execution_refused_providers(
    conn: &Connection,
    exec_id: &str,
    now: DateTime<Utc>,
) -> Result<Vec<String>> {
    let now = quota_reset_stamp(now);
    Ok(execution_quota_refusals(conn, exec_id)?
        .into_iter()
        .filter(|refusal| {
            refusal
                .reset_at
                .as_deref()
                .is_none_or(|reset| reset > now.as_str())
        })
        .map(|refusal| refusal.provider)
        .collect())
}

/// KT-1758 — SQL predicate over `task_executions e`: the execution's current
/// dispatch is a turn under way, claimed and its agent started. One definition
/// for the sweep's listing and for the check inside the reassignment.
const TURN_IN_PROGRESS_SQL: &str = "EXISTS (
         SELECT 1 FROM agent_dispatch_jobs AS live_turn
         WHERE live_turn.id = e.dispatch_job_id
           AND live_turn.status = 'Running'
           AND live_turn.agent_started_at IS NOT NULL
     )";

/// KT-1758 — SQL predicate over `task_executions e`: a `Working` execution whose
/// current dispatch is already terminal. A failed worker is handed to the next
/// link of its chain in that state (the execution is not parked for the
/// principal while Kronn is moving it), so it belongs to that hand-over until
/// the reassignment lands: the quota-return sweep must not move it as well.
const HANDING_OVER_SQL: &str = "(e.status = 'Working' AND EXISTS (
         SELECT 1 FROM agent_dispatch_jobs AS settled
         WHERE settled.id = e.dispatch_job_id
           AND settled.status IN ('Failed', 'Cancelled', 'Completed')
     ))";

/// KT-1758 — the worker of `exec_id` is mid-hand-over: `Working`, and its
/// current dispatch is terminal (see [`HANDING_OVER_SQL`]).
pub fn execution_handing_over(conn: &Connection, exec_id: &str) -> Result<bool> {
    Ok(conn.query_row(
        &format!("SELECT {HANDING_OVER_SQL} FROM task_executions e WHERE e.id = ?1"),
        [exec_id],
        |row| row.get(0),
    )?)
}

/// KT-1758 — the worker of `exec_id` is mid-turn: its current dispatch is
/// `Running` and its agent has started. A quota return must not replace it.
pub fn execution_turn_in_progress(conn: &Connection, exec_id: &str) -> Result<bool> {
    Ok(conn.query_row(
        &format!("SELECT {TURN_IN_PROGRESS_SQL} FROM task_executions e WHERE e.id = ?1"),
        [exec_id],
        |row| row.get(0),
    )?)
}

/// KT-1564 — executions a quota fallback moved to another provider whose
/// original provider announced a reset that has now passed. Only a worker that
/// is running on the alternative (or parked on its own quota refusal) is handed
/// back; a delivery awaiting review is left alone. Paused, human-gated and
/// finished runs are never listed.
///
/// KT-1758 — nor is a worker whose turn is under way (its dispatch is claimed
/// and its agent started): the return would cancel that turn and throw its work
/// away. It is listed again once that turn has ended, or never started.
///
/// KT-1758 — nor is a `Working` execution whose current dispatch is already
/// terminal: a failed worker's hand-over to the next link owns it until the
/// reassignment lands (see [`HANDING_OVER_SQL`]).
pub fn fallback_executions_past_origin_reset(
    conn: &Connection,
    now: DateTime<Utc>,
) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT e.id
         FROM task_execution_quota_origin q
         JOIN task_executions e ON e.id = q.task_execution_id
         JOIN planning_tasks t ON t.id = e.task_id
         WHERE q.reset_at IS NOT NULL
           AND q.reset_at <= ?1
           AND NOT {TURN_IN_PROGRESS_SQL}
           AND NOT {HANDING_OVER_SQL}
           AND COALESCE(e.worker_target_kind, '') <> 'cli'
           AND (e.status = 'Working'
                OR (e.status = 'Escalated'
                    AND EXISTS(SELECT 1 FROM task_execution_recovery r
                               WHERE r.task_execution_id = e.id
                                 AND r.recovery_reason = 'quota_exhausted:' || e.worker_agent_type)))
           AND t.status NOT IN ('done', 'archived')
           AND {RUN_ALLOWS_RESTART_SQL}
         ORDER BY q.created_at ASC, e.id ASC"
    ))?;
    let ids = stmt
        .query_map([quota_reset_stamp(now)], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

/// The worker a fallback left, once its announced reset has passed. `None`
/// when the execution has no such origin: its own current worker is then the
/// one a same-provider return goes back to.
pub(crate) fn due_quota_origin(
    conn: &Connection,
    exec_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<QuotaOrigin>> {
    Ok(quota_origin(conn, exec_id)?.filter(|origin| origin.is_due(now)))
}

/// KT-1713 — the worker a quota fallback left, when the window that justified
/// the fallback has ended and the execution still runs on the alternative.
/// `None`: no fallback in progress, the window is still open, a CLI session
/// owns the worker, or the execution is already back on its declared worker.
pub fn lapsed_fallback_origin(
    conn: &Connection,
    exec_id: &str,
    now: DateTime<Utc>,
) -> Result<Option<QuotaOrigin>> {
    let Some(origin) = due_quota_origin(conn, exec_id, now)? else {
        return Ok(None);
    };
    let Some(execution) = get_task_execution(conn, exec_id)? else {
        return Ok(None);
    };
    Ok(
        (execution.worker_target_kind != Some(MessageTargetKind::Cli)
            && !origin.is_worker_of(&execution))
        .then_some(origin),
    )
}

/// Re-checked inside the reassignment transaction of a resume that hands an
/// `Interrupted` execution back to its declared worker (KT-1713): the fallback
/// window must still be over and the execution still parked on the alternative.
pub fn ensure_fallback_lapsed_on_resume(
    conn: &Connection,
    exec_id: &str,
    target_provider: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let execution = get_task_execution(conn, exec_id)?
        .ok_or_else(|| anyhow::anyhow!("execution vanished before its fallback return"))?;
    if execution.status != TaskExecutionStatus::Interrupted {
        bail!("fallback return skipped: the execution is no longer interrupted");
    }
    match lapsed_fallback_origin(conn, exec_id, now)? {
        Some(origin) if origin.provider == target_provider => Ok(()),
        _ => bail!("fallback return skipped: the fallback window is still open or already left"),
    }
}

/// Re-checked inside the reassignment transaction, right before the sweep (a
/// backend actor) moves an execution. Between the sweep's read and that
/// transaction a human may have moved, paused or finished the execution: the
/// sweep then refuses instead of overriding them (KT-1564). `target_provider`
/// is the provider the sweep is about to hand the execution to.
pub fn ensure_quota_return_still_due(
    conn: &Connection,
    exec_id: &str,
    target_provider: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    let allowed: bool = conn.query_row(
        &format!("SELECT {RUN_ALLOWS_RESTART_SQL} FROM task_executions e WHERE e.id = ?1"),
        [exec_id],
        |row| row.get(0),
    )?;
    if !allowed {
        bail!("quota return skipped: the campaign or run is not running");
    }
    // The execution must still be what the sweep listed: a worker running on
    // the alternative, or parked on its own provider's quota refusal. A
    // delivery made since (`AwaitingReview`) or any other state is a decision
    // the sweep must not turn into a rejected delivery.
    let still_listed: bool = conn.query_row(
        "SELECT e.status = 'Working' OR (e.status = 'Escalated' AND EXISTS( \
             SELECT 1 FROM task_execution_recovery r \
             WHERE r.task_execution_id = e.id \
               AND r.recovery_reason = 'quota_exhausted:' || e.worker_agent_type)) \
         FROM task_executions e WHERE e.id = ?1",
        [exec_id],
        |row| row.get(0),
    )?;
    if !still_listed {
        bail!("quota return skipped: the execution is no longer working or parked on its quota");
    }
    // KT-1758 — the worker the sweep would replace is mid-turn: its dispatch is
    // claimed and its agent started. Cancelling it would discard that work
    // unsaved, so the return waits for the turn to end (the sweep asks again).
    // A worker that has not started yet is replaced as before: nothing is lost.
    if execution_turn_in_progress(conn, exec_id)? {
        bail!("quota return skipped: the worker is mid-turn; the return waits for it to end");
    }
    // KT-1758 — a failed worker is being handed to the next link of its chain:
    // that move owns the execution, and a second one would cancel what it queues.
    if execution_handing_over(conn, exec_id)? {
        bail!("quota return skipped: the execution is being handed to the next fallback link");
    }
    if let Some(origin) = quota_origin(conn, exec_id)? {
        let execution = get_task_execution(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("execution vanished before its quota return"))?;
        // Already back on the original worker: handing it "back" would replace
        // a live worker with itself and cancel its dispatch.
        if execution.status == TaskExecutionStatus::Working && origin.is_worker_of(&execution) {
            bail!("quota return skipped: the execution is already on its original worker");
        }
        if origin.is_due(now) && origin.provider == target_provider {
            return Ok(());
        }
    }
    let reset_passed = provider_quota_reset_at(conn, target_provider)?
        .is_some_and(|reset| reset <= quota_reset_stamp(now));
    if reset_passed && is_quota_retry_on_same_provider(conn, exec_id, target_provider)? {
        return Ok(());
    }
    bail!("quota return skipped: the execution is no longer parked on a passed quota reset")
}

/// One provider switch in an execution's history, oldest first (KT-1564). Read
/// from the `worker_reassigned` journal so the delivery report can name every
/// fallback instead of presenting the last provider as if it had always run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderChange {
    pub from: String,
    pub to: String,
    pub reason: String,
}

/// Every provider change of the execution, oldest first.
pub fn provider_changes(conn: &Connection, exec_id: &str) -> Result<Vec<ProviderChange>> {
    provider_changes_after(conn, exec_id, 0)
}

/// KT-1754 — those of the round being delivered: since a delivery last left its review.
pub fn provider_changes_of_round(conn: &Connection, exec_id: &str) -> Result<Vec<ProviderChange>> {
    let reviewed: i64 = conn.query_row(
        "SELECT COALESCE(MAX(rowid), 0) FROM task_execution_events \
         WHERE task_execution_id = ?1 AND from_status = 'AwaitingReview' \
           AND to_status = 'ChangesRequested'",
        [exec_id],
        |row| row.get(0),
    )?;
    provider_changes_after(conn, exec_id, reviewed)
}

fn provider_changes_after(
    conn: &Connection,
    exec_id: &str,
    after: i64,
) -> Result<Vec<ProviderChange>> {
    let mut stmt = conn.prepare(
        "SELECT changes_json FROM task_execution_events \
         WHERE task_execution_id = ?1 AND action = 'worker_reassigned' AND rowid > ?2 \
         ORDER BY created_at ASC, rowid ASC",
    )?;
    let rows = stmt
        .query_map(params![exec_id, after], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|json| {
            let value: serde_json::Value = serde_json::from_str(&json).ok()?;
            let text = |key: &str| value.get(key)?.as_str().map(str::to_owned);
            let (from, to) = (text("from_provider")?, text("provider")?);
            (from != to).then(|| ProviderChange {
                from,
                to,
                reason: text("reason").unwrap_or_default(),
            })
        })
        .collect())
}

/// Journal action of an integration merge that settled a citation-only doc
/// conflict without the worker (KT-1669).
pub const CITATIONS_SETTLED_ACTION: &str = "integration_citations_settled";

/// Record that the candidate merged at `merge_sha` settled a citation-only
/// conflict, so the delivery card can say so.
pub fn record_citations_settled(
    conn: &Connection,
    exec_id: &str,
    merge_sha: &str,
    settled: &crate::core::docs_citations::merge::Settlement,
    actor: &OrchestrationActor,
) -> Result<()> {
    record_execution_event(
        conn,
        exec_id,
        CITATIONS_SETTLED_ACTION,
        None,
        None,
        actor,
        serde_json::json!({
            "merge_sha": merge_sha,
            "docs": settled.docs,
            "moved": settled.moved,
            "reanchored": settled.reanchored,
        }),
    )
}

/// Every citation-only conflict the integration merges of an execution settled,
/// oldest first. Each merge stays in the branch's history, so a candidate that
/// was rebuilt after the target advanced adds to the earlier ones.
pub fn citations_settled(
    conn: &Connection,
    exec_id: &str,
) -> Result<Vec<crate::core::docs_citations::merge::Settlement>> {
    let mut stmt = conn.prepare(
        "SELECT changes_json FROM task_execution_events \
         WHERE task_execution_id = ?1 AND action = ?2 \
         ORDER BY created_at ASC, rowid ASC",
    )?;
    let rows = stmt
        .query_map(params![exec_id, CITATIONS_SETTLED_ACTION], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|json| {
            let value: serde_json::Value = serde_json::from_str(&json).ok()?;
            let names = |key: &str| -> Option<Vec<String>> {
                Some(
                    value
                        .get(key)?
                        .as_array()?
                        .iter()
                        .filter_map(|doc| doc.as_str().map(str::to_owned))
                        .collect(),
                )
            };
            Some(crate::core::docs_citations::merge::Settlement {
                docs: names("docs")?,
                moved: usize::try_from(value.get("moved")?.as_u64()?).ok()?,
                // Absent from a row journaled before clean merges were reported.
                reanchored: names("reanchored").unwrap_or_default(),
            })
        })
        .collect())
}

/// The canonical stored form of a reset instant. One fixed-width UTC shape, so
/// two stamps compare correctly as plain strings.
pub fn quota_reset_stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// The reset instant the provider announced for its current quota outage
/// (KT-838), when its refusal gave one. Display only: it never re-arms.
pub fn provider_quota_reset_at(conn: &Connection, provider: &str) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT reset_at FROM provider_quota_generations WHERE provider = ?1",
            [provider],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

/// True when reassigning `exec_id` to `provider` is the human retrying the very
/// provider whose quota stopped it: the execution is `Escalated` with the
/// `quota_exhausted:<provider>` marker for that same provider (KT-838).
pub fn is_quota_retry_on_same_provider(
    conn: &Connection,
    exec_id: &str,
    provider: &str,
) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM task_execution_recovery r
             JOIN task_executions e ON e.id = r.task_execution_id
             WHERE e.id = ?1
               AND e.status = 'Escalated'
               AND r.recovery_reason = ?2
         )",
        params![exec_id, format!("quota_exhausted:{provider}")],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

/// Records a human-confirmed provider re-arm without mutating historical
/// executions or recovery rows. Replaying the same key is a no-op. Safe to call
/// inside a caller's transaction: it only opens a savepoint.
pub fn rearm_provider_quota(
    conn: &Connection,
    provider: &str,
    idempotency_key: &str,
    actor_kind: &str,
    actor_id: Option<&str>,
) -> Result<bool> {
    in_savepoint(conn, |conn| {
        let now = Utc::now().to_rfc3339();
        let inserted = conn.execute(
            "INSERT OR IGNORE INTO provider_quota_rearm_events \
             (id, provider, idempotency_key, actor_kind, actor_id, rearmed_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                Uuid::new_v4().to_string(),
                provider,
                idempotency_key,
                actor_kind,
                actor_id,
                now
            ],
        )?;
        if inserted > 0 {
            let acknowledged_generation: i64 = conn.query_row(
                "SELECT COALESCE((SELECT latest_generation FROM provider_quota_generations WHERE provider = ?1), 0)",
                [provider],
                |row| row.get(0),
            )?;
            conn.execute(
                "INSERT INTO provider_quota_rearms \
                 (provider, rearmed_at, idempotency_key, acknowledged_generation) VALUES (?1, ?2, ?3, ?4) \
                 ON CONFLICT(provider) DO UPDATE SET rearmed_at = excluded.rearmed_at, \
                     idempotency_key = excluded.idempotency_key, acknowledged_generation = excluded.acknowledged_generation",
                params![provider, now, idempotency_key, acknowledged_generation],
            )?;
        }
        Ok(inserted > 0)
    })
}

/// Move an execution to `Blocked` and stamp a human-readable reason plus a structured
/// `code` (KT-328/KT-334: consumers branch on the code, never the prose), so a partial
/// provisioning failure leaves an explicitly resumable row (DoD-6) instead of a silent
/// orphan. The transition is the guarded, journaled CAS; the reason + code land in the
/// same savepoint. Returns whether the row moved (a raced terminal wins).
pub fn block_execution(
    conn: &Connection,
    exec_id: &str,
    actor: &OrchestrationActor,
    reason: &str,
    code: Option<BlockedReasonCode>,
) -> Result<bool> {
    in_savepoint(conn, |conn| {
        let moved = transition_execution(
            conn,
            exec_id,
            TaskExecutionStatus::Blocked,
            actor,
            serde_json::json!({
                "reason": reason,
                "code": code.map(|c| c.as_str()),
                "phase": "provisioning"
            }),
        )?;
        if moved {
            conn.execute(
                "UPDATE task_executions \
                 SET blocked_reason = ?2, blocked_reason_code = ?3, updated_at = ?4 \
                 WHERE id = ?1",
                params![
                    exec_id,
                    reason,
                    code.map(|c| c.as_str()),
                    Utc::now().to_rfc3339()
                ],
            )?;
        }
        Ok(moved)
    })
}

/// Park a refused integration, record why and tell the principal room.
///
/// Where the row parks depends on how far the saga got: `Approved` stays
/// approved (a retry re-anchors it), `Applying` moves to `Blocked` (its resume
/// re-checks the real target), and a row caught between anchor and apply moves
/// to `Interrupted` for a recovery decision. Returns the parked status, or `None`
/// when the row is in none of those states. A repeated refusal of an `Approved`
/// row posts nothing new.
pub fn hold_refused_integration(
    conn: &Connection,
    exec_id: &str,
    code: BlockedReasonCode,
    reason: &str,
    fix: &str,
    actor: &OrchestrationActor,
) -> Result<Option<TaskExecutionStatus>> {
    use TaskExecutionStatus::*;
    in_savepoint(conn, |conn| {
        let Some(execution) = get_task_execution(conn, exec_id)? else {
            return Ok(None);
        };
        let now = Utc::now();
        let stamp = |status: TaskExecutionStatus| -> Result<usize> {
            Ok(conn.execute(
                "UPDATE task_executions \
                 SET blocked_reason = ?2, blocked_reason_code = ?3, updated_at = ?4 \
                 WHERE id = ?1 AND status = ?5",
                params![
                    exec_id,
                    reason,
                    code.as_str(),
                    now.to_rfc3339(),
                    status.as_str()
                ],
            )?)
        };
        let parked = match execution.status {
            Approved => {
                if execution.blocked_reason_code == Some(code)
                    && execution.blocked_reason.as_deref() == Some(reason)
                {
                    return Ok(Some(Approved));
                }
                if stamp(Approved)? == 0 {
                    return Ok(None);
                }
                Approved
            }
            Applying => {
                let changes = serde_json::json!({
                    "reason": reason,
                    "code": code.as_str(),
                    "phase": "integration",
                });
                if !transition_execution(conn, exec_id, Blocked, actor, changes)? {
                    return Ok(None);
                }
                stamp(Blocked)?;
                Blocked
            }
            Integrating | Validating => {
                let changes = serde_json::json!({
                    "reason": reason,
                    "code": code.as_str(),
                    "recovery": "integration_refused",
                });
                if !transition_execution(conn, exec_id, Interrupted, actor, changes)? {
                    return Ok(None);
                }
                Interrupted
            }
            _ => return Ok(None),
        };
        // KT-2239 — a rerun refused at apply is held by that new cause: release the
        // timeout hold its resume left pending, or the status and send-back read it.
        if parked != Interrupted {
            release_validation_timeout_hold(conn, exec_id, parked)?;
        }
        record_execution_event(
            conn,
            exec_id,
            "integration_refused",
            None,
            None,
            actor,
            serde_json::json!({
                "reason": reason,
                "code": code.as_str(),
                "fix": fix,
                "parked": parked.as_str(),
            }),
        )?;
        announce_integration_refusal(conn, &execution, parked, reason, fix, now, false)?;
        Ok(Some(parked))
    })
}

/// The recovery reason prefix of a validation timeout hold (KT-2239): the row waits
/// for its principal, and a restart neither defers nor applies its decision.
pub const VALIDATION_TIMEOUT_REASON: &str = "validation_timeout";

/// Whether `recovery` is the still-pending decision of a validation timeout hold.
pub fn is_validation_timeout_hold(recovery: &TaskExecutionRecovery) -> bool {
    recovery.pending
        && recovery
            .recovery_reason
            .starts_with(VALIDATION_TIMEOUT_REASON)
}

/// KT-2239 — release the pending validation timeout hold of `exec_id`, now
/// parked `parked` for another cause. Any other pending decision is left as is.
fn release_validation_timeout_hold(
    conn: &Connection,
    exec_id: &str,
    parked: TaskExecutionStatus,
) -> Result<()> {
    let released = conn.execute(
        "UPDATE task_execution_recovery SET pending = 0, updated_at = ?2 \
         WHERE task_execution_id = ?1 AND pending = 1 AND instr(recovery_reason, ?3) = 1",
        params![exec_id, Utc::now().to_rfc3339(), VALIDATION_TIMEOUT_REASON],
    )?;
    if released > 0 {
        record_reconciliation_event(
            conn,
            "execution",
            exec_id,
            "validation_timeout_hold_released",
            serde_json::json!({ "parked": parked.as_str() }),
        )?;
    }
    Ok(())
}

/// The validation a timeout hold reports (KT-2239).
pub struct ValidationTimeoutHold<'a> {
    /// The durable machine reason (event, outcome): `validation_timeout: …`.
    pub reason: &'a str,
    pub command: &'a str,
    pub limit_secs: u64,
    pub ceiling_secs: u64,
    /// What the command printed before it was stopped.
    pub output: &'a str,
}

/// How many of the stopped command's last output lines the hold message shows.
const VALIDATION_TIMEOUT_OUTPUT_LINES: usize = 30;

/// Park an integration a validation's time limit stopped (KT-2239), its gated
/// decision stored in the same transaction so no restart sees the hold without it.
pub fn hold_validation_timeout(
    conn: &Connection,
    exec_id: &str,
    hold: &ValidationTimeoutHold<'_>,
    action: ExecutionRecoveryAction,
    decision: &str,
    actor: &OrchestrationActor,
) -> Result<bool> {
    in_savepoint(conn, |conn| {
        let Some(execution) = get_task_execution(conn, exec_id)? else {
            return Ok(false);
        };
        if !matches!(
            execution.status,
            TaskExecutionStatus::Integrating | TaskExecutionStatus::Validating
        ) {
            return Ok(false);
        }
        let code = BlockedReasonCode::IntegrationRefused;
        let changes = serde_json::json!({
            "reason": hold.reason,
            "code": code.as_str(),
            "recovery": VALIDATION_TIMEOUT_REASON,
        });
        if !transition_execution(
            conn,
            exec_id,
            TaskExecutionStatus::Interrupted,
            actor,
            changes,
        )? {
            return Ok(false);
        }
        let Some(held) = get_task_execution(conn, exec_id)? else {
            bail!("execution {exec_id} vanished on its validation timeout hold");
        };
        let Some(run) = get_orchestration_run(conn, &held.orchestration_run_id)? else {
            bail!("orchestration run of {exec_id} vanished on its validation timeout hold");
        };
        set_execution_recovery(
            conn,
            &held,
            &run,
            action,
            &format!("{VALIDATION_TIMEOUT_REASON}: {decision}"),
        )?;
        let lang = crate::db::discussions::room_lang(conn, &held.parent_discussion_id);
        record_execution_event(
            conn,
            exec_id,
            "integration_refused",
            None,
            None,
            actor,
            serde_json::json!({
                "reason": hold.reason,
                "code": code.as_str(),
                "fix": validation_timeout_fix(action, lang),
                "parked": TaskExecutionStatus::Interrupted.as_str(),
                "recovery_action": action.as_str(),
            }),
        )?;
        announce_validation_timeout(conn, &held, &run, hold, action, Utc::now())?;
        Ok(true)
    })
}

/// The one-line action a validation timeout hold owes the principal, worded
/// from the decision a resume would apply.
fn validation_timeout_fix(action: ExecutionRecoveryAction, lang: RoomLang) -> &'static str {
    match action {
        ExecutionRecoveryAction::RunValidations => lang.pick(
            "Relancez les validations sur le même candidat (`task_exec_resume`), ou renvoyez le \
             travail au worker avec un motif (`task_exec_review` avec `request_changes`).",
            "Rerun the validations on the same candidate (`task_exec_resume`), or send the work \
             back to the worker with a reason (`task_exec_review` with `request_changes`).", "Vuelve a lanzar las validaciones sobre el mismo candidato (`task_exec_resume`), o devuelve el trabajo al worker con un motivo (`task_exec_review` con `request_changes`).", "在同一候选上重新运行验证（`task_exec_resume`），或附上理由将工作退回给 worker（`task_exec_review` 配合 `request_changes`）。",
        ),
        ExecutionRecoveryAction::RebuildCandidate => lang.pick(
            "Reconstruisez le candidat sur la pointe de la branche cible et relancez toutes les \
             validations (`task_exec_resume`), ou renvoyez le travail au worker avec un motif \
             (`task_exec_review` avec `request_changes`).",
            "Rebuild the candidate on the target branch's tip and rerun every validation \
             (`task_exec_resume`), or send the work back to the worker with a reason \
             (`task_exec_review` with `request_changes`).", "Reconstruye el candidato sobre la punta de la rama de destino y vuelve a lanzar todas las validaciones (`task_exec_resume`), o devuelve el trabajo al worker con un motivo (`task_exec_review` con `request_changes`).", "在目标分支的最新提交上重建候选并重新运行全部验证（`task_exec_resume`），或附上理由将工作退回给 worker（`task_exec_review` 配合 `request_changes`）。",
        ),
        _ => lang.pick(
            "Appliquez la décision de reprise enregistrée (`task_exec_resume`), ou renvoyez le \
             travail au worker avec un motif (`task_exec_review` avec `request_changes`).",
            "Apply the stored recovery decision (`task_exec_resume`), or send the work back to \
             the worker with a reason (`task_exec_review` with `request_changes`).", "Aplica la decisión de reanudación registrada (`task_exec_resume`), o devuelve el trabajo al worker con un motivo (`task_exec_review` con `request_changes`).", "应用已记录的恢复决定（`task_exec_resume`），或附上理由将工作退回给 worker（`task_exec_review` 配合 `request_changes`）。",
        ),
    }
}

/// The last lines of a stopped command's output, without Kronn's timeout marker.
fn validation_timeout_output_tail(output: &str, lang: RoomLang) -> String {
    let lines: Vec<&str> = output
        .lines()
        .filter(|line| crate::core::orchestration_messages::parse_timeout_marker(line).is_none())
        .collect();
    let start = lines.len().saturating_sub(VALIDATION_TIMEOUT_OUTPUT_LINES);
    let tail = lines[start..].join("\n");
    if tail.trim().is_empty() {
        return lang
            .pick(
                "(aucune sortie)",
                "(no output)",
                "(sin salida)",
                "（无输出）",
            )
            .to_string();
    }
    crate::core::orchestration_messages::fenced_output(&tail, lang)
}

/// Post a validation timeout hold in the principal room: it names only what Kronn
/// has not done, the rerun worded from the decision actually stored.
fn announce_validation_timeout(
    conn: &Connection,
    execution: &TaskExecution,
    run: &OrchestrationRun,
    hold: &ValidationTimeoutHold<'_>,
    action: ExecutionRecoveryAction,
    now: DateTime<Utc>,
) -> Result<()> {
    let exec_id = execution.id.as_str();
    let occurrence: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_execution_events \
         WHERE task_execution_id = ?1 AND action = 'integration_refused'",
        [exec_id],
        |row| row.get(0),
    )?;
    let task: Option<(i64, String)> = conn
        .query_row(
            "SELECT task_number, title FROM planning_tasks WHERE id = ?1",
            [&execution.task_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((task_number, title)) = task else {
        return Ok(());
    };
    let parent = execution.parent_discussion_id.as_str();
    let Some(principal) = crate::db::discussions::get_discussion(conn, parent)? else {
        return Ok(());
    };
    let reference = format!("KT-{task_number}");
    let lang = RoomLang::from_code(&principal.language);
    // A room transcript is kept and sent to models: the command can carry a credential.
    // The output tail is redacted by `fenced_output`.
    let command = crate::core::redact::redact_stored_text(hold.command);
    let (limit, ceiling) = (hold.limit_secs, hold.ceiling_secs);
    let output = validation_timeout_output_tail(hold.output, lang);
    let campaign = run.kind == OrchestrationRunKind::Campaign;
    let body = lang.pick(
        format!(
            "L'exécution `{exec_id}` (**{title}**) est approuvée, mais la validation `{command}` \
             de son candidat d'intégration a atteint sa limite de temps après {limit} s \
             (plafond {ceiling} s) avant de finir.\n\n\
             Kronn n'a pas renvoyé le travail au worker et n'a relancé aucun worker. \
             L'exécution est `Interrupted` et attend votre décision ; Kronn n'a rien intégré à \
             la branche cible.\n\n\
             Dernières lignes de la sortie :\n\n{output}"
        ),
        format!(
            "Execution `{exec_id}` (**{title}**) is approved, but the validation `{command}` of \
             its integration candidate hit its time limit after {limit}s (ceiling {ceiling}s) \
             before it finished.\n\n\
             Kronn has not sent the work back to the worker and has relaunched no worker. The \
             execution is `Interrupted` and waits for your decision; Kronn has integrated \
             nothing into the target branch.\n\n\
             Last lines of the output:\n\n{output}"
        ),
        format!(
            "La ejecución `{exec_id}` (**{title}**) está aprobada, pero la validación `{command}` \
             de su candidato de integración alcanzó su límite de tiempo tras {limit} s \
             (tope {ceiling} s) antes de terminar.\n\n\
             Kronn no ha devuelto el trabajo al worker y no ha relanzado ningún worker. La \
             ejecución está en `Interrupted` y espera tu decisión; Kronn no ha integrado nada \
             en la rama de destino.\n\n\
             Últimas líneas de la salida:\n\n{output}"
        ),
        format!(
            "执行 `{exec_id}`（**{title}**）已获批准，但其集成候选的验证 `{command}` \
             在 {limit} 秒后（上限 {ceiling} 秒）达到时间限制，未能完成。\n\n\
             Kronn 没有把工作退回给 worker，也没有重新启动任何 worker。该执行处于 \
             `Interrupted` 状态，等待您的决定；Kronn 没有向目标分支集成任何内容。\n\n\
             输出的最后几行：\n\n{output}"
        ),
    );
    let rerun = match action {
        ExecutionRecoveryAction::RunValidations => lang.pick(
            "relancer les validations sur ce même candidat, sans nouvelle livraison : \
             `task_exec_resume` ; une validation déjà passée sur ce candidat n'est pas rejouée. \
             Si la branche cible a avancé d'ici là, la reprise reconstruit le candidat sur sa \
             pointe et rejoue toutes les validations.",
            "rerun the validations on this same candidate, with no new delivery: \
             `task_exec_resume`; a validation that already passed on this candidate is not run \
             again. If the target branch has moved by then, the resume rebuilds the candidate \
             on its tip and reruns every validation.",
            "volver a lanzar las validaciones sobre este mismo candidato, sin nueva entrega: \
             `task_exec_resume`; una validación ya superada en este candidato no se repite. \
             Si la rama de destino ha avanzado entretanto, la reanudación reconstruye el \
             candidato sobre su punta y repite todas las validaciones.",
            "在同一候选上重新运行验证，无需新的交付：`task_exec_resume`；在此候选上已通过的验证不会重跑。\
             如果届时目标分支已前进，恢复操作会在其最新提交上重建候选并重跑全部验证。",
        ),
        ExecutionRecoveryAction::RebuildCandidate => lang.pick(
            "la branche cible a avancé pendant la validation : `task_exec_resume` reconstruit le \
             candidat sur sa pointe et rejoue toutes les validations, sans nouvelle livraison.",
            "the target branch moved during the validation: `task_exec_resume` rebuilds the \
             candidate on its tip and reruns every validation, with no new delivery.",
            "la rama de destino avanzó durante la validación: `task_exec_resume` reconstruye el \
             candidato sobre su punta y repite todas las validaciones, sin nueva entrega.",
            "验证期间目标分支已前进：`task_exec_resume` 会在其最新提交上重建候选并重跑全部验证，无需新的交付。",
        ),
        _ => lang.pick(
            "`task_exec_resume` applique la décision de reprise enregistrée (voir \
             `task_exec_status`), sans nouvelle livraison.",
            "`task_exec_resume` applies the stored recovery decision (see `task_exec_status`), \
             with no new delivery.",
            "`task_exec_resume` aplica la decisión de reanudación registrada (consulta \
             `task_exec_status`), sin nueva entrega.",
            "`task_exec_resume` 会应用已记录的恢复决定（参见 `task_exec_status`），无需新的交付。",
        ),
    };
    let limit_setting = if campaign {
        lang.pick(
            "la limite se règle par validation (`timeout_secs`) dans la politique de la \
             campagne, sous le plafond de Paramètres > Workers ou des réglages du projet ; \
             `task_exec_reassign` avec `validations` est refusé pour une exécution de campagne.",
            "the limit is set per validation (`timeout_secs`) in the campaign's policy, under \
             the ceiling of Settings > Workers or the project's settings; `task_exec_reassign` \
             with `validations` is refused for an execution of a campaign.",
            "el límite se ajusta por validación (`timeout_secs`) en la política de la campaña, \
             bajo el tope de Ajustes > Workers o de los ajustes del proyecto; \
             `task_exec_reassign` con `validations` se rechaza para una ejecución de campaña.",
            "时间限制按验证在活动策略中设置（`timeout_secs`），不超过 设置 > Workers 或项目设置中的上限；\
             对活动中的执行，带 `validations` 的 `task_exec_reassign` 会被拒绝。",
        )
    } else {
        lang.pick(
            "la limite se règle par validation (`timeout_secs`, `task_exec_reassign` avec \
             `validations`) sous le plafond de Paramètres > Workers ou des réglages du projet.",
            "the limit is set per validation (`timeout_secs`, `task_exec_reassign` with \
             `validations`) under the ceiling of Settings > Workers or the project's settings.",
            "el límite se ajusta por validación (`timeout_secs`, `task_exec_reassign` con \
             `validations`) bajo el tope de Ajustes > Workers o de los ajustes del proyecto.",
            "时间限制按验证设置（`timeout_secs`，`task_exec_reassign` 配合 `validations`），\
             不超过 设置 > Workers 或项目设置中的上限。",
        )
    };
    let next = lang.pick(
        format!(
            "**Deux choix :**\n\
             - {rerun}\n\
             - renvoyer le travail au worker avec un motif : `task_exec_review` avec \
             `request_changes` et ce motif en `comment` ; le worker reçoit la commande et sa \
             sortie.\n\n\
             Si la machine était chargée (builds concurrents), attendez qu'elle se libère avant \
             de relancer ; {limit_setting}"
        ),
        format!(
            "**Two choices:**\n\
             - {rerun}\n\
             - send the work back to the worker with a reason: `task_exec_review` with \
             `request_changes` and that reason as `comment`; the worker gets the command and \
             its output.\n\n\
             If the machine was loaded (concurrent builds), wait for it to free up before \
             rerunning; {limit_setting}"
        ),
        format!(
            "**Dos opciones:**\n\
             - {rerun}\n\
             - devolver el trabajo al worker con un motivo: `task_exec_review` con \
             `request_changes` y ese motivo como `comment`; el worker recibe el comando y su \
             salida.\n\n\
             Si la máquina estaba cargada (builds simultáneos), espera a que se libere antes \
             de relanzar; {limit_setting}"
        ),
        format!(
            "**两种选择：**\n\
             - {rerun}\n\
             - 附上理由将工作退回给 worker：使用 `task_exec_review` 配合 \
             `request_changes`，并把理由写在 `comment` 中；worker 会收到该命令及其输出。\n\n\
             如果当时机器负载较高（并发构建），请等它空闲后再重新运行；{limit_setting}"
        ),
    );
    let headline = lang.pick(
        "Validation arrêtée par sa limite de temps",
        "Validation stopped by its time limit",
        "Validación detenida por su límite de tiempo",
        "验证因时间限制被停止",
    );
    let highlight = lang.pick(
        format!("{reference} est approuvée ; une validation a atteint sa limite de temps."),
        format!("{reference} is approved; a validation hit its time limit."),
        format!("{reference} está aprobada; una validación alcanzó su límite de tiempo."),
        format!("{reference} 已获批准；有一项验证达到了时间限制。"),
    );
    let message = DiscussionMessage {
        id: format!("orch-integration-refused:{exec_id}:{occurrence}"),
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content: format!("**{headline} — {reference}**\n\n{body}\n\n{next}"),
        agent_type: None,
        timestamp: now,
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Orchestration,
    };
    let targets = [principal_notice_target(conn, exec_id, principal.agent)?];
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        conn,
        parent,
        &message,
        &targets,
        &[],
        None,
    )?;
    crate::db::discussion_important::publish_steering_card(
        conn,
        parent,
        &message.id,
        crate::db::discussion_important::SteeringCard {
            category: crate::db::discussion_important::ImportantCategory::HumanActionRequired,
            dedup_key: &format!("orch.integration.refused.{exec_id}.{occurrence}"),
            title: &format!(
                "{reference} — {}",
                lang.pick(
                    "validation arrêtée par sa limite de temps",
                    "validation stopped by its time limit"
                , "validación detenida por su límite de tiempo", "验证因时间限制被停止")
            ),
            highlight: &highlight,
            impact: lang.pick(
                "La branche cible n'avance pas tant que vous n'avez pas relancé les validations \
                 ou renvoyé le travail.",
                "The target branch does not advance until you rerun the validations or send the \
                 work back.", "La rama de destino no avanza hasta que vuelvas a lanzar las validaciones o devuelvas el trabajo.", "在您重新运行验证或退回工作之前，目标分支不会前进。",
            ),
            action_required: crate::db::discussion_important::ImportantAction::owed(
                validation_timeout_fix(action, lang),
                lang.pick("Humain", "Human", "Persona", "人工"),
            ),
            references: crate::db::discussion_important::ImportantReferences {
                task_ref: Some(reference.clone()),
                execution_id: Some(exec_id.to_string()),
                ..Default::default()
            },
        },
        &message.timestamp.to_rfc3339(),
    )?;
    Ok(())
}

/// Post the refusal in the principal room, message and steering card together.
/// `landed`: the target already moved, only the task could not close (KT-1515).
fn announce_integration_refusal(
    conn: &Connection,
    execution: &TaskExecution,
    parked: TaskExecutionStatus,
    reason: &str,
    fix: &str,
    now: DateTime<Utc>,
    landed: bool,
) -> Result<()> {
    let exec_id = execution.id.as_str();
    let occurrence: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_execution_events \
         WHERE task_execution_id = ?1 AND action = 'integration_refused'",
        [exec_id],
        |row| row.get(0),
    )?;
    let task: Option<(i64, String)> = conn
        .query_row(
            "SELECT task_number, title FROM planning_tasks WHERE id = ?1",
            [&execution.task_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((task_number, title)) = task else {
        return Ok(());
    };
    let parent = execution.parent_discussion_id.as_str();
    let Some(principal) = crate::db::discussions::get_discussion(conn, parent)? else {
        return Ok(());
    };
    let reference = format!("KT-{task_number}");
    let lang = RoomLang::from_code(&principal.language);
    // KT-2239 — a reason or a fix can quote a validation command or its output.
    let redact = crate::core::redact::redact_stored_text;
    let (reason, fix) = (redact(reason), redact(fix));
    let (headline, body, next, highlight) = if landed {
        (
            lang.pick(
                "Tâche non clôturée",
                "Task not closed",
                "Tarea no cerrada",
                "任务未关闭",
            ),
            lang.pick(
                format!(
                    "L'exécution `{exec_id}` (**{title}**) est appliquée sur la branche cible, \
                     mais sa tâche n'a pas pu être clôturée : {reason}\n\n\
                     Elle est `Interrupted` ; la branche cible porte déjà le commit approuvé."
                ),
                format!(
                    "Execution `{exec_id}` (**{title}**) is applied to the target branch, but \
                     its task could not be closed: {reason}\n\n\
                     It is `Interrupted`; the target branch already carries the approved commit."
                ),
                format!(
                    "La ejecución `{exec_id}` (**{title}**) está aplicada en la rama de destino, \
                     pero su tarea no se pudo cerrar: {reason}\n\n\
                     Está en `Interrupted`; la rama de destino ya lleva el commit aprobado."
                ),
                format!(
                    "执行 `{exec_id}`（**{title}**）已应用到目标分支，但其任务无法关闭：{reason}\n\n\
                     它处于 `Interrupted`；目标分支已包含获批准的提交。"
                ),
            ),
            lang.pick(
                "Puis relancez avec `task_exec_resume` : Kronn clôt l'exécution sans redéplacer \
                 la branche cible.",
                "Then resume with `task_exec_resume`: Kronn closes the execution without moving \
                 the target branch again.",
                "Luego reanuda con `task_exec_resume`: Kronn cierra la ejecución sin volver a \
                 mover la rama de destino.",
                "然后用 `task_exec_resume` 恢复：Kronn 会关闭该执行，而不再移动目标分支。",
            ),
            lang.pick(
                format!("{reference} est intégrée mais sa tâche reste ouverte."),
                format!("{reference} is integrated but its task stays open."),
                format!("{reference} está integrada, pero su tarea sigue abierta."),
                format!("{reference} 已集成，但其任务仍处于打开状态。"),
            ),
        )
    } else {
        match parked {
            TaskExecutionStatus::ChangesRequested => (
                lang.pick(
                    "Conflit de fusion",
                    "Merge conflict",
                    "Conflicto de fusión",
                    "合并冲突",
                ),
                lang.pick(
                    format!("L’intégration de **{title}** est suspendue. {reason}\n\nLe worker HTTP ne peut pas fusionner les branches. La branche cible est intacte et le worktree est conservé."),
                    format!("Integration of **{title}** is on hold. {reason}\n\nThe HTTP worker cannot merge branches. The target is unchanged and the worktree is preserved."),
                    format!("La integración de **{title}** está en espera. {reason}\n\nEl worker HTTP no puede fusionar ramas. La rama de destino está intacta y el worktree se conserva."),
                    format!("**{title}** 的集成已暂停。{reason}\n\nHTTP worker 无法合并分支。目标分支保持不变，工作树已保留。"),
                ),
                lang.pick(
                    "La nouvelle livraison devra être vérifiée.",
                    "Review the new delivery before integration.",
                    "Revisa la nueva entrega antes de la integración.",
                    "集成前请审查新的交付。",
                ),
                lang.pick(
                    format!("{reference} nécessite un worker capable de résoudre le conflit Git."),
                    format!("{reference} needs a worker able to resolve the Git conflict."),
                    format!("{reference} necesita un worker capaz de resolver el conflicto de Git."),
                    format!("{reference} 需要一个能够解决 Git 冲突的 worker。"),
                ),
            ),
            TaskExecutionStatus::Blocked => (
                lang.pick(
                    "Intégration suspendue",
                    "Integration suspended",
                    "Integración suspendida",
                    "集成已暂停",
                ),
                lang.pick(
                    format!(
                        "L'exécution `{exec_id}` (**{title}**) est validée, mais n'a pas pu être \
                         appliquée sur la branche cible : {reason}\n\n\
                         Elle est mise en attente (`Blocked`) ; la branche cible n'a pas bougé."
                    ),
                    format!(
                        "Execution `{exec_id}` (**{title}**) is validated, but could not be applied \
                         to the target branch: {reason}\n\n\
                         It is put on hold (`Blocked`); the target branch did not move."
                    ),
                    format!(
                        "La ejecución `{exec_id}` (**{title}**) está validada, pero no se pudo \
                         aplicar en la rama de destino: {reason}\n\n\
                         Queda en espera (`Blocked`); la rama de destino no se ha movido."
                    ),
                    format!(
                        "执行 `{exec_id}`（**{title}**）已通过验证，但无法应用到目标分支：{reason}\n\n\
                         它已被搁置（`Blocked`）；目标分支没有变化。"
                    ),
                ),
                lang.pick(
                    "Puis relancez avec `task_exec_resume` : Kronn revérifie la branche cible et \
                     reconstruit le candidat si elle a avancé.",
                    "Then resume with `task_exec_resume`: Kronn re-checks the target branch and \
                     rebuilds the candidate if it advanced.",
                    "Luego reanuda con `task_exec_resume`: Kronn vuelve a comprobar la rama de \
                     destino y reconstruye el candidato si ha avanzado.",
                    "然后用 `task_exec_resume` 恢复：Kronn 会重新检查目标分支，若其已前进则重建候选。",
                ),
                lang.pick(
                    format!("{reference} est validée mais n'est pas appliquée."),
                    format!("{reference} is validated but not applied."),
                    format!("{reference} está validada, pero no aplicada."),
                    format!("{reference} 已通过验证，但尚未应用。"),
                ),
            ),
            TaskExecutionStatus::Interrupted => (
                lang.pick(
                    "Intégration interrompue",
                    "Integration interrupted",
                    "Integración interrumpida",
                    "集成已中断",
                ),
                lang.pick(
                    format!(
                        "L'exécution `{exec_id}` (**{title}**) n'a pas pu construire son candidat \
                         d'intégration : {reason}\n\n\
                         Elle est `Interrupted` ; la branche cible n'a pas bougé."
                    ),
                    format!(
                        "Execution `{exec_id}` (**{title}**) could not build its integration \
                         candidate: {reason}\n\n\
                         It is `Interrupted`; the target branch did not move."
                    ),
                    format!(
                        "La ejecución `{exec_id}` (**{title}**) no pudo construir su candidato \
                         de integración: {reason}\n\n\
                         Está en `Interrupted`; la rama de destino no se ha movido."
                    ),
                    format!(
                        "执行 `{exec_id}`（**{title}**）无法构建其集成候选：{reason}\n\n\
                         它处于 `Interrupted`；目标分支没有变化。"
                    ),
                ),
                lang.pick(
                    "Puis relancez avec `task_exec_resume` : le candidat est reconstruit sur la \
                     pointe réelle de la branche cible.",
                    "Then resume with `task_exec_resume`: the candidate is rebuilt on the real tip \
                     of the target branch.",
                    "Luego reanuda con `task_exec_resume`: el candidato se reconstruye sobre la \
                     punta real de la rama de destino.",
                    "然后用 `task_exec_resume` 恢复：候选会在目标分支的实际最新提交上重建。",
                ),
                lang.pick(
                    format!("{reference} est approuvée mais son intégration est interrompue."),
                    format!("{reference} is approved but its integration is interrupted."),
                    format!("{reference} está aprobada, pero su integración está interrumpida."),
                    format!("{reference} 已获批准，但其集成已中断。"),
                ),
            ),
            _ => (
                lang.pick(
                    "Intégration bloquée",
                    "Integration blocked",
                    "Integración bloqueada",
                    "集成受阻",
                ),
                lang.pick(
                    format!(
                        "L'exécution `{exec_id}` (**{title}**) est approuvée, mais son intégration \
                         n'a pas pu démarrer : {reason}"
                    ),
                    format!(
                        "Execution `{exec_id}` (**{title}**) is approved, but its integration \
                         could not start: {reason}"
                    ),
                    format!(
                        "La ejecución `{exec_id}` (**{title}**) está aprobada, pero su integración \
                         no pudo empezar: {reason}"
                    ),
                    format!(
                        "执行 `{exec_id}`（**{title}**）已获批准，但其集成无法开始：{reason}"
                    ),
                ),
                lang.pick(
                    "Puis relancez l'intégration (`task_exec_resume` ou nouvelle approbation) : \
                     l'approbation reste acquise.",
                    "Then restart the integration (`task_exec_resume` or a new approval): the \
                     approval stays acquired.",
                    "Luego relanza la integración (`task_exec_resume` o una nueva aprobación): \
                     la aprobación se mantiene.",
                    "然后重新启动集成（`task_exec_resume` 或重新批准）：已有的批准依然有效。",
                ),
                lang.pick(
                    format!("{reference} est approuvée mais n'est pas intégrée."),
                    format!("{reference} is approved but not integrated."),
                    format!("{reference} está aprobada, pero no integrada."),
                    format!("{reference} 已获批准，但尚未集成。"),
                ),
            ),
        }
    };
    let message = DiscussionMessage {
        id: format!("orch-integration-refused:{exec_id}:{occurrence}"),
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content: format!(
            "**{headline} — {reference}**\n\n{body}\n\n**{}** {fix} {next}",
            lang.pick("Correctif :", "Fix:", "Corrección:", "修复：")
        ),
        agent_type: None,
        timestamp: now,
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Orchestration,
    };
    let targets = [principal_notice_target(conn, exec_id, principal.agent)?];
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        conn,
        parent,
        &message,
        &targets,
        &[],
        None,
    )?;
    crate::db::discussion_important::publish_steering_card(
        conn,
        parent,
        &message.id,
        crate::db::discussion_important::SteeringCard {
            category: crate::db::discussion_important::ImportantCategory::HumanActionRequired,
            dedup_key: &format!("orch.integration.refused.{exec_id}.{occurrence}"),
            title: &format!(
                "{reference} — {}",
                lang.pick(
                    "intégration bloquée",
                    "integration blocked",
                    "integración bloqueada",
                    "集成受阻"
                )
            ),
            highlight: &highlight,
            impact: if landed {
                lang.pick(
                    "La tâche reste ouverte tant que la cause n'est pas corrigée.",
                    "The task stays open until the cause is fixed.",
                    "La tarea sigue abierta mientras la causa no se corrija.",
                    "在原因修复之前，该任务保持打开。",
                )
            } else {
                lang.pick(
                    "La branche cible n'avance pas tant que la cause n'est pas corrigée.",
                    "The target branch does not advance until the cause is fixed.",
                    "La rama de destino no avanza mientras la causa no se corrija.",
                    "在原因修复之前，目标分支不会前进。",
                )
            },
            action_required: crate::db::discussion_important::ImportantAction::owed(
                &fix,
                lang.pick("Humain", "Human", "Persona", "人工"),
            ),
            references: crate::db::discussion_important::ImportantReferences {
                task_ref: Some(reference.clone()),
                execution_id: Some(exec_id.to_string()),
                ..Default::default()
            },
        },
        &message.timestamp.to_rfc3339(),
    )?;
    Ok(())
}

/// KT-1515 — the target moved but the task could not close: journal it and tell
/// the principal room, unless the last refusal of the execution said the same.
pub fn announce_landed_refusal(
    conn: &Connection,
    exec_id: &str,
    reason: &str,
    fix: &str,
    actor: &OrchestrationActor,
) -> Result<()> {
    in_savepoint(conn, |conn| {
        let Some(execution) = get_task_execution(conn, exec_id)? else {
            return Ok(());
        };
        let last: Option<String> = conn
            .query_row(
                "SELECT changes_json FROM task_execution_events \
                 WHERE task_execution_id = ?1 AND action = 'integration_refused' \
                 ORDER BY created_at DESC, rowid DESC LIMIT 1",
                [exec_id],
                |row| row.get(0),
            )
            .optional()?;
        let repeated = last
            .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
            .is_some_and(|last| last["landed"] == true && last["reason"] == reason);
        if repeated {
            return Ok(());
        }
        let parked = TaskExecutionStatus::Interrupted;
        record_execution_event(
            conn,
            exec_id,
            "integration_refused",
            None,
            None,
            actor,
            serde_json::json!({
                "reason": reason,
                "code": BlockedReasonCode::IntegrationRefused.as_str(),
                "fix": fix,
                "parked": parked.as_str(),
                "landed": true,
            }),
        )?;
        announce_integration_refusal(conn, &execution, parked, reason, fix, Utc::now(), true)
    })
}

/// The id prefix of a Docker elevation card: only Kronn posts a message under
/// it, so an answer to its question is a human's decision on Kronn's request.
pub const DOCKER_ELEVATION_PREFIX: &str = "orch-elevation:docker:";

/// The key prefix of Docker elevation cards, reserved whole to Kronn (KT-2085):
/// the UI styles any key under it as one, and an answer grants only on Kronn's.
pub const DOCKER_ELEVATION_KEY_PREFIX: &str = "kronn-elevation-docker";

/// Whether `message_id` is a Docker elevation card Kronn posted: its id prefix
/// and the orchestration kind. Ingest and the answer path share this one test.
pub fn is_kronn_docker_elevation_message(conn: &Connection, message_id: &str) -> Result<bool> {
    if !message_id.starts_with(DOCKER_ELEVATION_PREFIX) {
        return Ok(false);
    }
    let kind: Option<Option<String>> = conn
        .query_row(
            "SELECT kind FROM messages WHERE id = ?1",
            [message_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(kind.flatten().as_deref() == Some("orchestration"))
}

/// The key of an execution's Docker elevation card (KT-2087): one per
/// execution, so two executions held in one room each get a card the human can
/// answer, and a later refusal of the same execution opens a new round of it.
fn docker_elevation_key(exec_id: &str) -> String {
    let id: String = exec_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let mut key = format!("{DOCKER_ELEVATION_KEY_PREFIX}.{id}");
    key.truncate(100);
    key
}

/// Ask the human, on a `kronn-question` card, whether this execution's
/// validations may reach Docker: refuse, this discussion, or the project
/// (KT-1433). One card per refusal, none while its card still waits; answering
/// it is handled by `api::discussion_questions::apply_elevation`.
pub fn post_docker_elevation_card(conn: &Connection, exec_id: &str) -> Result<()> {
    let Some(execution) = get_task_execution(conn, exec_id)? else {
        return Ok(());
    };
    let parent = execution.parent_discussion_id.as_str();
    let Some(principal) = crate::db::discussions::get_discussion(conn, parent)? else {
        return Ok(());
    };
    let occurrence: i64 = conn.query_row(
        "SELECT COUNT(*) FROM messages WHERE discussion_id = ?1 AND id LIKE ?2",
        params![parent, format!("{DOCKER_ELEVATION_PREFIX}{exec_id}:%")],
        |row| row.get(0),
    )?;
    let key = docker_elevation_key(exec_id);
    let lang = RoomLang::from_code(&principal.language);
    let card = serde_json::json!({
        "version": 1,
        "key": key,
        "question": lang.pick(
            "Autoriser Docker pour les validations d'intégration ?",
            "Allow Docker for the integration validations?", "¿Permitir Docker para las validaciones de integración?", "是否允许集成验证使用 Docker？",
        ),
        "context": lang.pick(
            "Une validation passe par Docker, que le bac à sable des validations garde fermé. Le socket Docker donne les droits de l'hôte : n'accordez que si vous faites confiance aux validations de ce projet. Après un accord, l'intégration reprend seule.",
            "A validation goes through Docker, which the validation sandbox keeps closed. The Docker socket carries the host's rights: grant it only if you trust this project's validations. Once granted, the integration resumes on its own.", "Una validación pasa por Docker, que el sandbox de las validaciones mantiene cerrado. El socket de Docker da los derechos del host: concédelo solo si confías en las validaciones de este proyecto. Tras un acuerdo, la integración se reanuda sola.", "有一项验证需要使用 Docker，而验证沙箱默认将其关闭。Docker 套接字拥有主机的权限：仅当您信任此项目的验证时才授予。授予后，集成会自动继续。",
        ),
        "options": [
            {"id": "deny", "label": lang.pick("Refuser", "Refuse", "Rechazar", "拒绝")},
            {"id": "discussion", "label": lang.pick("Autoriser pour cette discussion", "Allow for this discussion", "Permitir para esta discusión", "对此讨论允许")},
            {"id": "project", "label": lang.pick("Autoriser pour le projet", "Allow for the project", "Permitir para el proyecto", "对该项目允许")},
        ],
    });
    let title = lang.pick(
        "Élévation demandée — Docker",
        "Elevation requested — Docker",
        "Elevación solicitada — Docker",
        "已请求提升权限 — Docker",
    );
    let message_id = format!("{DOCKER_ELEVATION_PREFIX}{exec_id}:{occurrence}");
    post_orchestrator_card(conn, exec_id, parent, &message_id, title, &key, &card)
}

/// Post `card`, a `kronn-question` Kronn asks a human, under its `title`, in
/// `parent`: none while a card of `key` still waits for its answer.
fn post_orchestrator_card(
    conn: &Connection,
    exec_id: &str,
    parent: &str,
    message_id: &str,
    title: &str,
    key: &str,
    card: &serde_json::Value,
) -> Result<()> {
    let message = DiscussionMessage {
        id: message_id.to_string(),
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content: format!(
            "**{title}**\n\n```kronn-question\n{}\n```",
            serde_json::to_string(card)?
        ),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Orchestration,
    };
    // The message and its card together, or the message and the reason its
    // card was refused: never a dead fence alone (KT-2087).
    in_savepoint(conn, |conn| {
        // Its card still waiting answers for this refusal too: a second one could not be recorded.
        let waiting: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM discussion_questions
              WHERE discussion_id = ?1 AND state = 'pending'
                AND (question_key = ?2 OR substr(question_key, 1, length(?2) + 1) = ?2 || '~'))",
            params![parent, key],
            |row| row.get(0),
        )?;
        if waiting {
            return Ok(());
        }
        crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
            conn,
            parent,
            &message,
            &[],
            &[],
            None,
        )?;
        let invalid =
            (crate::core::uplink::required::<crate::core::uplink::MessageQuestionIngest>()?.0)(
                conn,
                parent,
                &message.id,
                &message.content,
            )?;
        if !invalid.is_empty() {
            tracing::warn!(execution_id = %exec_id, ?invalid, "Kronn card refused");
            let mut report = crate::core::anti_halluc::LintReport::empty();
            report.invalid_cards = invalid;
            conn.execute(
                "UPDATE messages SET lint_report = ?2 WHERE id = ?1",
                params![message.id, serde_json::to_string(&report)?],
            )?;
        }
        Ok(())
    })
}

/// KT-1485 — the id prefix of the card Kronn posts when one environment refusal
/// repeats on one candidate: only Kronn posts a message under it.
pub const ENVIRONMENT_REPEAT_PREFIX: &str = "orch-environment-repeat:";

/// KT-1485 — the key prefix of those cards, one per execution.
pub const ENVIRONMENT_REPEAT_KEY_PREFIX: &str = "kronn-environment-repeat";

/// KT-1485 — the answer to that card that runs the validations again.
pub const ENVIRONMENT_RELAUNCH: &str = "relaunch";

/// KT-1485 — the journal action of a validation the environment refused.
pub const ENVIRONMENT_REFUSED_ACTION: &str = "environment_refused";

/// KT-1485 — journal that the environment refused a validation of `candidate`
/// (`command`; `cause` is the fix that names it), and say whether the
/// integration refusal before the one this hold just journaled was that same
/// refusal of the same candidate.
pub fn record_environment_refusal(
    conn: &Connection,
    exec_id: &str,
    candidate: &str,
    command: &str,
    cause: &str,
    actor: &OrchestrationActor,
) -> Result<bool> {
    in_savepoint(conn, |conn| {
        let mut statement = conn.prepare(
            "SELECT action, changes_json FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action IN ('integration_refused', ?2) \
             ORDER BY created_at DESC, rowid DESC LIMIT 2",
        )?;
        let latest = statement
            .query_map(params![exec_id, ENVIRONMENT_REFUSED_ACTION], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let repeated = matches!(latest.as_slice(), [(current, _), (previous, changes)]
        if current == "integration_refused"
            && previous == ENVIRONMENT_REFUSED_ACTION
            && serde_json::from_str::<serde_json::Value>(changes).is_ok_and(|changes| {
                changes["candidate"] == candidate
                    && changes["command"] == command
                    && changes["cause"] == cause
            }));
        record_execution_event(
            conn,
            exec_id,
            ENVIRONMENT_REFUSED_ACTION,
            None,
            None,
            actor,
            serde_json::json!({
                "candidate": candidate,
                "command": command,
                "cause": cause,
                "repeated": repeated,
            }),
        )?;
        Ok(repeated)
    })
}

/// KT-1485 — the journal action that binds an environment repeat card to the
/// candidate it was posted for.
pub const ENVIRONMENT_CARD_ACTION: &str = "environment_card";

/// KT-1485 — the current environment repeat card of `exec_id` (its message id
/// and key), while the integration hold of the candidate it was posted for is
/// still the execution's state. A card about an earlier candidate, or an
/// earlier card of the same one, is not current.
fn current_environment_card(conn: &Connection, exec_id: &str) -> Result<Option<(String, String)>> {
    let latest: Option<String> = conn
        .query_row(
            "SELECT changes_json FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 \
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![exec_id, ENVIRONMENT_CARD_ACTION],
            |row| row.get(0),
        )
        .optional()?;
    let Some(binding) = latest
        .as_deref()
        .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
    else {
        return Ok(None);
    };
    let held_on = get_task_execution(conn, exec_id)?
        .filter(|execution| {
            execution.status == TaskExecutionStatus::Interrupted
                && matches!(
                    execution.interrupted_from_status,
                    Some(TaskExecutionStatus::Integrating | TaskExecutionStatus::Validating)
                )
        })
        .and_then(|execution| execution.candidate_merge_sha);
    let (Some(card), Some(key), Some(candidate)) = (
        binding["card"].as_str(),
        binding["key"].as_str(),
        binding["candidate"].as_str(),
    ) else {
        return Ok(None);
    };
    Ok((held_on.as_deref() == Some(candidate)).then(|| (card.to_string(), key.to_string())))
}

/// KT-1485 — the key of the current environment repeat card of `exec_id` while
/// it waits for a human: no other attempt is made until it is answered.
pub fn pending_environment_arbitration(conn: &Connection, exec_id: &str) -> Result<Option<String>> {
    let Some((card, key)) = current_environment_card(conn, exec_id)? else {
        return Ok(None);
    };
    let waiting: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM discussion_questions \
         WHERE source_message_id = ?1 AND state = 'pending')",
        [&card],
        |row| row.get(0),
    )?;
    Ok(waiting.then_some(key))
}

/// KT-1485 — ask the human, on a `kronn-question` card, to repair what refused
/// the same validation twice on one candidate, then relaunch it. One card per
/// repeat, none while its card still waits; its answer is read by
/// [`environment_relaunch_of`].
pub fn post_environment_repeat_card(
    conn: &Connection,
    exec_id: &str,
    candidate: &str,
    command: &str,
    cause: &str,
) -> Result<()> {
    let Some(execution) = get_task_execution(conn, exec_id)? else {
        return Ok(());
    };
    let parent = execution.parent_discussion_id.as_str();
    let Some(principal) = crate::db::discussions::get_discussion(conn, parent)? else {
        return Ok(());
    };
    let occurrence: i64 = conn.query_row(
        "SELECT COUNT(*) FROM messages WHERE discussion_id = ?1 \
         AND substr(id, 1, length(?2)) = ?2",
        params![parent, format!("{ENVIRONMENT_REPEAT_PREFIX}{exec_id}:")],
        |row| row.get(0),
    )?;
    let id: String = exec_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    // One key per card: an answer to one never settles another.
    let mut key = format!("{ENVIRONMENT_REPEAT_KEY_PREFIX}.{id}");
    key.truncate(90);
    let key = format!("{key}.{occurrence}");
    let lang = RoomLang::from_code(&principal.language);
    let context = lang.pick(
        format!("L'environnement a refusé deux fois de suite la validation `{command}` sur le même candidat, pour la même cause : {cause} Kronn ne la relance plus d'elle-même ni à la demande du principal. Réparez l'environnement, puis relancez : l'intégration reprend seule si la validation passe."),
        format!("The environment refused the validation `{command}` twice in a row on the same candidate, for the same cause: {cause} Kronn no longer reruns it, on its own or at the principal's request. Repair the environment, then relaunch: the integration resumes on its own if the validation passes."),
        format!("El entorno rechazó dos veces seguidas la validación `{command}` sobre el mismo candidato, por la misma causa: {cause} Kronn ya no la relanza, ni por sí mismo ni a petición del principal. Repara el entorno y relánzala: la integración se reanuda sola si la validación pasa."),
        format!("环境连续两次以相同原因拒绝了同一候选上的验证 `{command}`：{cause} Kronn 不再自动或应主代理要求重新运行它。请修复环境后重新运行：验证通过后集成会自动继续。"),
    );
    let card = serde_json::json!({
        "version": 1,
        "key": key,
        "question": lang.pick(
            "La même validation a été refusée deux fois par l'environnement : la relancer ?",
            "The environment refused the same validation twice: relaunch it?",
            "El entorno rechazó la misma validación dos veces: ¿relanzarla?",
            "环境两次拒绝了同一验证：是否重新运行？",
        ),
        "context": context,
        "options": [
            {"id": ENVIRONMENT_RELAUNCH, "label": lang.pick(
                "Environnement réparé : relancer la validation",
                "Environment repaired: relaunch the validation",
                "Entorno reparado: relanzar la validación",
                "环境已修复：重新运行验证",
            )},
            {"id": "hold", "label": lang.pick(
                "Laisser l'intégration en attente",
                "Leave the integration on hold",
                "Dejar la integración en espera",
                "让集成保持等待",
            )},
        ],
    });
    let title = lang.pick(
        "Arbitrage demandé — environnement",
        "Arbitration requested — environment",
        "Arbitraje solicitado — entorno",
        "需要裁决 — 环境",
    );
    let message_id = format!("{ENVIRONMENT_REPEAT_PREFIX}{exec_id}:{occurrence}");
    post_orchestrator_card(conn, exec_id, parent, &message_id, title, &key, &card)?;
    let posted: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
        [&message_id],
        |row| row.get(0),
    )?;
    if posted {
        record_execution_event(
            conn,
            exec_id,
            ENVIRONMENT_CARD_ACTION,
            None,
            None,
            &OrchestrationActor {
                kind: crate::models::PlanningActorKind::Backend,
                id: Some("orchestrator".into()),
                session_id: None,
                source_message_id: Some(message_id.clone()),
                token_declared: false,
            },
            serde_json::json!({ "card": message_id, "key": key, "candidate": candidate }),
        )?;
    }
    Ok(())
}

/// KT-1485 — the execution whose validations a human's answer (`chosen`) to
/// Kronn's environment repeat card relaunches: only the current card of an
/// execution still held on its candidate. `None` for any other answer or card.
pub fn environment_relaunch_of(
    conn: &Connection,
    source_message_id: &str,
    chosen: &[String],
) -> Result<Option<String>> {
    let Some(rest) = source_message_id.strip_prefix(ENVIRONMENT_REPEAT_PREFIX) else {
        return Ok(None);
    };
    let relaunch = chosen.iter().any(|choice| choice == ENVIRONMENT_RELAUNCH);
    let Some((exec_id, _occurrence)) = rest.rsplit_once(':').filter(|_| relaunch) else {
        return Ok(None);
    };
    // A late answer to an earlier card, or about an earlier candidate, acts on nothing.
    let current = current_environment_card(conn, exec_id)?;
    if current.as_ref().map(|(card, _)| card.as_str()) != Some(source_message_id) {
        return Ok(None);
    }
    // Kronn's own message, not an agent's look-alike.
    let kind: Option<Option<String>> = conn
        .query_row(
            "SELECT kind FROM messages WHERE id = ?1",
            [source_message_id],
            |row| row.get(0),
        )
        .optional()?;
    if kind.flatten().as_deref() != Some("orchestration") {
        return Ok(None);
    }
    Ok(Some(exec_id.to_string()))
}

/// The answers to a Docker elevation card that open Docker: a widening, which
/// asks for the strong confirmation when one is enrolled (KT-2332).
pub fn docker_elevation_grants(choice: &str) -> bool {
    choice == "discussion" || choice == "project"
}

/// Record a human's answer to a Docker elevation card (KT-1433): `project`
/// opens Docker to the run's project (never narrowing a full access),
/// `discussion` to the run's discussion only. Returns the execution to resume,
/// or `None` for a refusal, an unknown card, or a message Kronn did not post.
pub fn record_docker_elevation(
    conn: &Connection,
    message_id: &str,
    choice: &str,
    human: &str,
) -> Result<Option<String>> {
    let Some(rest) = message_id.strip_prefix(DOCKER_ELEVATION_PREFIX) else {
        return Ok(None);
    };
    let Some((exec_id, _occurrence)) = rest.rsplit_once(':') else {
        return Ok(None);
    };
    if !docker_elevation_grants(choice) {
        return Ok(None);
    }
    // Kronn's own message, not an agent's look-alike.
    if !is_kronn_docker_elevation_message(conn, message_id)? {
        return Ok(None);
    }
    let Some(execution) = get_task_execution(conn, exec_id)? else {
        return Ok(None);
    };
    let Some(run) = get_orchestration_run(conn, &execution.orchestration_run_id)? else {
        return Ok(None);
    };
    if choice == "project" {
        let Some(project_id) = run.project_id.as_deref() else {
            return Ok(None);
        };
        if crate::db::projects::validations_access(conn, project_id)?
            == crate::models::ValidationsAccess::Sandbox
        {
            crate::db::projects::set_validations_access(
                conn,
                project_id,
                crate::models::ValidationsAccess::Docker,
            )?;
        }
    } else {
        crate::db::projects::grant_discussion_capability(
            conn,
            &run.discussion_id,
            "validations_docker",
            human,
        )?;
    }
    Ok(Some(exec_id.to_string()))
}

/// Inputs to [`commit_provisioning_checkpoint`] — the single atomic commit that
/// makes an execution durably launchable (ADR §4bis; DoD-7/8).
pub struct ProvisioningCheckpoint<'a> {
    pub exec_id: &'a str,
    /// The sub-discussion the brief is posted into.
    pub sub_discussion_id: &'a str,
    /// `KT-###` or the task uuid — the CAS resolves it.
    pub task_reference: &'a str,
    /// Attempt-scoped dedupe suffix (0 at launch; KT-319 bumps it).
    pub attempt_no: u32,
    /// The pre-built brief (its `id` is set deterministically by the caller).
    pub brief: &'a DiscussionMessage,
    /// The native worker identity (`DiscussionAgent`/`Agent`). A `Cli` kind is
    /// refused by the saga before we get here (its handshake is KT-328).
    pub target: &'a MessageTarget,
    pub actor: &'a OrchestrationActor,
}

/// The verdict of the final checkpoint.
pub enum CheckpointOutcome {
    /// Everything committed: brief + single dispatch visible, execution `Working`,
    /// task `InProgress`. Carries the dispatch job id pinned onto the execution.
    Committed { dispatch_job_id: String },
    /// The task-CAS refused (`NotTodo`/`BlockedByActive`); the WHOLE commit rolled
    /// back — no brief, no job, execution still `Provisioning`, task still `Todo`.
    TaskNotStarted(crate::db::planning::StartTaskCheckpoint),
    /// The execution left `Provisioning` beneath us (a raced cancel/interrupt);
    /// the whole commit rolled back.
    ExecutionRaced,
}

/// The final anti-race checkpoint of atomic provisioning (DoD-7/8). In ONE SQLite
/// transaction it (1) inserts the brief + its exact typed target + the single
/// native dispatch via the `_within_tx` variant, (2) pins the returned job id onto
/// the execution, (3) CAS `Provisioning → Working`, and (4) CAS the task
/// `Todo → InProgress` as the sole anti-race authority. Nothing is visible to the
/// dispatcher (`list_runnable_ids`) or `wait_for_peer` until `commit` — so a
/// worker can never start while the task is still `Todo`. Any refusal or raced
/// move rolls the entire commit back (the `Transaction` drops un-committed).
pub fn commit_provisioning_checkpoint(
    conn: &Connection,
    input: &ProvisioningCheckpoint,
) -> Result<CheckpointOutcome> {
    ensure_task_worker_transport_compatible(input.target)?;
    if matches!(input.target.kind, MessageTargetKind::Cli) {
        bail!(
            "Cli worker is not launchable in V1 (KT-328 handshake) — refuse before the checkpoint"
        );
    }
    let tx = conn.unchecked_transaction()?;

    // KT-2226 — only a launch still `Provisioning` dispatches. The transition
    // guard below also lets `Interrupted` (from `Provisioning`) resume into
    // `Working`: a warm-up parked by the stall watchdog would be dispatched
    // by its own late checkpoint, still holding its pending resume decision.
    let provisioning = get_task_execution(&tx, input.exec_id)?
        .is_some_and(|execution| execution.status == TaskExecutionStatus::Provisioning);
    if !provisioning {
        return Ok(CheckpointOutcome::ExecutionRaced);
    }

    // (1) Brief + typed target + the single native dispatch — all inside THIS tx.
    let targets = [input.target.clone()];
    let dispatch_key = format!("orch-dispatch:{}:{}", input.exec_id, input.attempt_no);
    let job_id = Uuid::new_v4().to_string();
    // DiscussionAgent → principal (no override); Agent → punctual override.
    let agent_override = match input.target.kind {
        MessageTargetKind::Agent => Some(&input.target.agent_type),
        _ => None,
    };
    let specs = [crate::db::discussions::UserDispatchSpec {
        job_id: &job_id,
        agent_override,
        dedupe_key: Some(&dispatch_key),
        connection_id: None,
    }];
    let (_sort_order, jobs) =
        crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
            &tx,
            input.sub_discussion_id,
            input.brief,
            &targets,
            &specs,
            None, // backend author — no CLI session
        )?;
    // Single-task native provisioning enqueues EXACTLY one job. Assert it (a Vec of
    // >1 would be a silent double-enqueue) rather than a lenient `.first()`.
    let [job] = &jobs[..] else {
        bail!(
            "provisioning checkpoint expected exactly one native dispatch, got {}",
            jobs.len()
        );
    };
    attach_execution_dispatch(&tx, input.exec_id, &job.id)?;

    // (2) Execution Provisioning → Working (guarded, journaled).
    let moved = transition_execution(
        &tx,
        input.exec_id,
        TaskExecutionStatus::Working,
        input.actor,
        serde_json::json!({ "phase": "launchable", "dispatch_job_id": job.id }),
    )?;
    if !moved {
        // Raced out of Provisioning — return without commit; `tx` drops = rollback.
        return Ok(CheckpointOutcome::ExecutionRaced);
    }

    // (3) Sole anti-race authority: task Todo → InProgress in the SAME tx.
    match crate::db::planning::mark_task_in_progress_within_tx(
        &tx,
        input.task_reference,
        input.actor,
    )? {
        crate::db::planning::StartTaskCheckpoint::Started => {
            let dispatch_job_id = job.id.clone();
            tx.commit()?;
            Ok(CheckpointOutcome::Committed { dispatch_job_id })
        }
        // Non-Started: return without commit — task stays Todo, execution stays
        // Provisioning, no brief/job visible.
        other => Ok(CheckpointOutcome::TaskNotStarted(other)),
    }
}

/// Inputs to [`commit_cli_provisioning_checkpoint`] — the FINAL atomic checkpoint of
/// a CLI-worker handshake (KT-328 tranche 2, commit 2). The twin of
/// [`ProvisioningCheckpoint`], but the brief carries a `Cli` target and ZERO native
/// dispatch (the joined worker is woken by `wait_for_peer`, KT-330), and it also
/// settles the control offer and posts the durable "session attached" notice.
pub struct CliProvisioningCheckpoint<'a> {
    pub exec_id: &'a str,
    /// The sub-discussion the work brief is posted into.
    pub sub_discussion_id: &'a str,
    /// The origin room the durable attach notice is posted into.
    pub origin_discussion_id: &'a str,
    /// `KT-###` or the task uuid — the task CAS resolves it.
    pub task_reference: &'a str,
    /// The opaque control-offer id being settled (must be `accepting`).
    pub offer_id: &'a str,
    /// The pre-built work brief (its `id` is deterministic per `(exec, attempt)`).
    pub brief: &'a DiscussionMessage,
    /// The exact `Cli` worker target the brief is addressed to.
    pub target: &'a MessageTarget,
    /// The durable "session accepted execution X for child room Y" notice for the
    /// origin room. The session stays in that room while the worker grant is active.
    pub attach_notice: &'a DiscussionMessage,
    pub actor: &'a OrchestrationActor,
}

/// The verdict of the CLI final checkpoint.
pub enum CliCheckpointOutcome {
    /// Everything committed: brief visible in the child (Cli-targeted, no dispatch),
    /// execution `Working`, task `InProgress`, offer `accepted`, attach notice posted.
    Committed,
    /// Idempotent resume: the offer is already `accepted` — the handshake committed on
    /// a prior attempt, so this is a no-op (a crash after commit re-converges here).
    AlreadyCommitted,
    /// The offer is not `accepting` (accept was never staged, or it settled otherwise);
    /// `status` names the real state. Never a false success.
    OfferNotAccepting {
        status: crate::models::WorkerOfferStatus,
    },
    /// The task-CAS refused (`NotTodo`/`BlockedByActive`); the WHOLE commit rolled back
    /// — no brief, no notice, execution still `Blocked`, task still `Todo`, offer still
    /// `accepting` (resumable).
    TaskNotStarted(crate::db::planning::StartTaskCheckpoint),
    /// The execution or offer raced beneath us; the whole commit rolled back.
    ExecutionRaced,
}

/// The final anti-race checkpoint of a CLI-worker handshake (KT-328 tranche 2). In ONE
/// SQLite transaction it (1) resumes the durable hold `Blocked → Provisioning` (the
/// park set `blocked_from = Provisioning`, so it clears back exactly there — ADR §3),
/// (2) posts the durable work brief into the CHILD with the exact `Cli` target and ZERO
/// dispatch while the accepting API returns its content directly, (3) CAS
/// `Provisioning → Working`, (4) CAS the task `Todo → InProgress` as the sole anti-race
/// authority, (5) settles the offer `accepting → accepted`, and (6) posts the durable
/// activation notice into the ORIGIN room. Nothing is visible until
/// `commit`; any refusal or raced move rolls the ENTIRE commit back (the `Transaction`
/// drops un-committed). Idempotent: an already-`accepted` offer short-circuits to
/// `AlreadyCommitted` before touching anything, and the brief/notice ids are
/// deterministic so a resume from `accepting` re-runs cleanly.
pub fn commit_cli_provisioning_checkpoint(
    conn: &Connection,
    input: &CliProvisioningCheckpoint,
) -> Result<CliCheckpointOutcome> {
    use crate::models::WorkerOfferStatus;
    if !matches!(input.target.kind, MessageTargetKind::Cli) {
        bail!("commit_cli_provisioning_checkpoint requires a Cli worker target");
    }
    let offer =
        crate::db::worker_offers::get_worker_offer(conn, input.offer_id)?.ok_or_else(|| {
            anyhow::anyhow!(
                "worker offer {} vanished before the checkpoint",
                input.offer_id
            )
        })?;
    match offer.status {
        WorkerOfferStatus::Accepted => return Ok(CliCheckpointOutcome::AlreadyCommitted),
        WorkerOfferStatus::Accepting => {}
        status => return Ok(CliCheckpointOutcome::OfferNotAccepting { status }),
    }

    let tx = conn.unchecked_transaction()?;

    // (1) Resume the durable hold to its origin (Blocked → Provisioning).
    let moved = transition_execution(
        &tx,
        input.exec_id,
        TaskExecutionStatus::Provisioning,
        input.actor,
        serde_json::json!({ "phase": "worker_accepted", "worker": "cli" }),
    )?;
    if !moved {
        return Ok(CliCheckpointOutcome::ExecutionRaced);
    }

    // (2) Durable work brief into the CHILD: exact Cli target, ZERO dispatch. The
    // accepting API returns the same content directly because the joined session keeps
    // polling its principal room rather than transferring into this child.
    let targets = [input.target.clone()];
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        &tx,
        input.sub_discussion_id,
        input.brief,
        &targets,
        &[],
        None,
    )?;

    // (3) Execution Provisioning → Working.
    let moved = transition_execution(
        &tx,
        input.exec_id,
        TaskExecutionStatus::Working,
        input.actor,
        serde_json::json!({ "phase": "launchable", "worker": "cli" }),
    )?;
    if !moved {
        return Ok(CliCheckpointOutcome::ExecutionRaced);
    }

    // (4) Sole anti-race authority: task Todo → InProgress in the SAME tx.
    match crate::db::planning::mark_task_in_progress_within_tx(
        &tx,
        input.task_reference,
        input.actor,
    )? {
        crate::db::planning::StartTaskCheckpoint::Started => {}
        other => return Ok(CliCheckpointOutcome::TaskNotStarted(other)),
    }

    // (5) Settle the offer accepting → accepted. A lost CAS (a raced cancel/expire)
    // rolls the whole commit back rather than committing a half-done handshake.
    if !crate::db::worker_offers::transition_offer_status(
        &tx,
        input.offer_id,
        WorkerOfferStatus::Accepting,
        WorkerOfferStatus::Accepted,
        None,
    )? {
        return Ok(CliCheckpointOutcome::ExecutionRaced);
    }

    // (6) Durable activation notice in the ORIGIN room (no target, no dispatch → visible
    // timeline entry, no spawn). The session remains in this room.
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        &tx,
        input.origin_discussion_id,
        input.attach_notice,
        &[],
        &[],
        None,
    )?;

    tx.commit()?;
    Ok(CliCheckpointOutcome::Committed)
}

/// The verdict of the CLI rework re-accept checkpoint (KT-319 tranche 3b, DoD-9).
pub enum CliReworkOutcome {
    /// The hold resumed `Blocked → Provisioning → Working` and the offer settled
    /// `accepting → accepted`.
    Resumed,
    /// Idempotent resume: the offer is already `accepted` (a crash after commit or a
    /// duplicate re-accept re-converges here) — a no-op.
    AlreadyResumed,
    /// The offer is not `accepting` (the re-accept was never staged, or it settled
    /// otherwise); `status` names the real state. Never a false success.
    OfferNotAccepting {
        status: crate::models::WorkerOfferStatus,
    },
    /// The execution raced beneath the `Blocked → Working` CAS, or the offer settle lost
    /// its CAS; the whole commit rolled back — resumable.
    ExecutionRaced,
}

pub enum CliReassignmentOutcome {
    Resumed,
    AlreadyResumed,
    OfferNotAccepting {
        status: crate::models::WorkerOfferStatus,
    },
    ExecutionRaced,
}

/// Final checkpoint for a CLI reassignment after the exact replacement session
/// accepted and was moved to the existing child discussion. The task is already
/// InProgress, so this settles only the interrupted execution, the bounded
/// handoff message and the offer — atomically, without replaying provisioning.
pub fn commit_cli_reassignment_checkpoint(
    conn: &Connection,
    exec_id: &str,
    offer_id: &str,
    child_discussion_id: &str,
    handoff: &DiscussionMessage,
    target: &MessageTarget,
    actor: &OrchestrationActor,
) -> Result<CliReassignmentOutcome> {
    use crate::models::WorkerOfferStatus;
    let offer = crate::db::worker_offers::get_worker_offer(conn, offer_id)?
        .ok_or_else(|| anyhow::anyhow!("worker offer {offer_id} vanished"))?;
    match offer.status {
        WorkerOfferStatus::Accepted => return Ok(CliReassignmentOutcome::AlreadyResumed),
        WorkerOfferStatus::Accepting => {}
        status => return Ok(CliReassignmentOutcome::OfferNotAccepting { status }),
    }
    let tx = conn.unchecked_transaction()?;
    if !transition_execution(
        &tx,
        exec_id,
        TaskExecutionStatus::Working,
        actor,
        serde_json::json!({ "phase": "cli_reassignment_accepted" }),
    )? {
        return Ok(CliReassignmentOutcome::ExecutionRaced);
    }
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        &tx,
        child_discussion_id,
        handoff,
        std::slice::from_ref(target),
        &[],
        None,
    )?;
    if !crate::db::worker_offers::transition_offer_status(
        &tx,
        offer_id,
        WorkerOfferStatus::Accepting,
        WorkerOfferStatus::Accepted,
        None,
    )? {
        return Ok(CliReassignmentOutcome::ExecutionRaced);
    }
    clear_execution_recovery(&tx, exec_id, "cli_worker_reassigned")?;
    tx.commit()?;
    Ok(CliReassignmentOutcome::Resumed)
}

/// The atomic re-accept checkpoint for a CLI worker resuming after a request_changes (KT-319
/// tranche 3b, DoD-9). The re-offer re-entered the provisioning handshake and parked the
/// execution `Provisioning → Blocked`; the worker re-accepted (offer now `accepting`), so in
/// ONE tx this (1) resumes the Provisioning-origin hold `Blocked → Provisioning → Working` —
/// the EXACT mirror of the initial handshake checkpoint, reusing its resume machinery — and
/// (2) settles the offer `accepting → accepted`.
///
/// Unlike the INITIAL handshake checkpoint it deliberately runs NO task-CAS and NO session
/// move: the task is ALREADY `InProgress` and the session ALREADY in the child (both from the
/// first accept — a request_changes leaves them untouched, only the round/attempt/status
/// change). The anti-race authority the task-CAS held at provisioning is REPLACED, not
/// removed, by the two CAS here: the offer `pending → accepting` stage (in
/// `accept_worker_offer`) already elected ONE staging winner — the loser never reaches this
/// checkpoint — and the `Blocked → Working` CAS elects one commit winner. A concurrent or
/// duplicate re-accept therefore yields exactly one `Resumed`; the rest are refused or
/// idempotent. No brief is re-posted — the findings reached the worker in the child at
/// request_changes time (DoD-4). Idempotent: an already-`accepted` offer short-circuits to
/// `AlreadyResumed` before touching anything.
pub fn commit_cli_rework_checkpoint(
    conn: &Connection,
    exec_id: &str,
    offer_id: &str,
    actor: &OrchestrationActor,
) -> Result<CliReworkOutcome> {
    use crate::models::WorkerOfferStatus;
    let offer = crate::db::worker_offers::get_worker_offer(conn, offer_id)?.ok_or_else(|| {
        anyhow::anyhow!("worker offer {offer_id} vanished before the rework checkpoint")
    })?;
    match offer.status {
        WorkerOfferStatus::Accepted => return Ok(CliReworkOutcome::AlreadyResumed),
        WorkerOfferStatus::Accepting => {}
        status => return Ok(CliReworkOutcome::OfferNotAccepting { status }),
    }

    let tx = conn.unchecked_transaction()?;
    // (1) Resume the Provisioning-origin hold `Blocked → Provisioning` (the re-offer parked it
    //     there, so `blocked_resume_allowed(Provisioning, Provisioning)` clears it), then
    //     `Provisioning → Working` — the EXACT mirror of the initial handshake checkpoint.
    if !transition_execution(
        &tx,
        exec_id,
        TaskExecutionStatus::Provisioning,
        actor,
        serde_json::json!({ "phase": "worker_reaccepted", "worker": "cli" }),
    )? {
        return Ok(CliReworkOutcome::ExecutionRaced);
    }
    if !transition_execution(
        &tx,
        exec_id,
        TaskExecutionStatus::Working,
        actor,
        serde_json::json!({ "phase": "rework_launchable", "worker": "cli" }),
    )? {
        return Ok(CliReworkOutcome::ExecutionRaced);
    }
    // (2) Settle the offer `accepting → accepted` (the second CAS). A lost CAS rolls the whole
    //     resume back rather than committing a half-done re-accept.
    if !crate::db::worker_offers::transition_offer_status(
        &tx,
        offer_id,
        WorkerOfferStatus::Accepting,
        WorkerOfferStatus::Accepted,
        None,
    )? {
        return Ok(CliReworkOutcome::ExecutionRaced);
    }
    tx.commit()?;
    Ok(CliReworkOutcome::Resumed)
}

/// Inputs to [`commit_delivery_checkpoint`] — the atomic worker-delivery step (KT-319
/// tranche 2). One SQLite transaction persists the manifest, flips the execution
/// `Working → AwaitingReview` (guarded + journaled via [`transition_execution`], never a
/// bare UPDATE), records the queryable `review_requested` obligation and posts the
/// principal-targeted review request into the PARENT room. Nothing is visible until
/// commit; any raced move rolls the whole commit back.
pub enum DeliveryDispatchExpectation<'a> {
    /// The caller is a joined CLI worker whose durable session identity is the
    /// authorization boundary. Its execution may still have a native dispatch;
    /// this variant deliberately imposes no dispatch-column constraint.
    Unconstrained,
    Exact(&'a str),
}

pub struct DeliveryCheckpoint<'a> {
    pub exec_id: &'a str,
    pub attempt_no: u32,
    /// Spawned CLI workers pin the immutable dispatch that started their
    /// process. The delivery transaction compares it with the current row so
    /// an intervening rework cannot accept a stale worker's manifest.
    pub dispatch_expectation: DeliveryDispatchExpectation<'a>,
    /// The exact HEAD delivered (denormalized onto the delivery row for the DoD-5 check).
    pub head_sha: &'a str,
    /// The full validated DeliveryManifest v1 bytes.
    pub manifest_json: &'a str,
    /// The principal (parent) room the review request is posted into.
    pub parent_discussion_id: &'a str,
    /// Pre-built review-request message. Its id is deterministic per `(exec, attempt)`,
    /// which keeps a resume from posting a second obligation — but the PRIMARY KEY is
    /// not what enforces that: a violation here would abort the whole delivery, not
    /// skip one insert. The attempt guard in `reassign_execution_worker` is what keeps
    /// the identity unique; `commit_delivery_checkpoint` re-keys defensively (KT-648).
    pub review_request: &'a DiscussionMessage,
    /// The exact principal target the review request is addressed to (the parent's native
    /// agent). Posted with ZERO dispatch: a joined-CLI principal is woken via
    /// `wait_for_peer` (KT-330); the API queues a native principal's review turn after
    /// this commit (KT-2507).
    pub principal_target: &'a MessageTarget,
    /// The `review_requested` event payload — carries the TARGETED principal identity so
    /// the obligation is auditable and queryable, never merely deduced (DoD-3).
    pub review_requested_changes: serde_json::Value,
    pub actor: &'a OrchestrationActor,
}

/// The verdict of the delivery checkpoint.
pub enum DeliveryCheckpointOutcome {
    /// Manifest persisted, execution `AwaitingReview`, obligation recorded + review posted.
    Delivered,
    /// Idempotent resume: the execution is already `AwaitingReview` WITH a delivery row for
    /// this attempt — a crash/double-click re-converges here as a no-op (DoD-8).
    AlreadyDelivered,
    /// The execution is not `Working` (nor an already-delivered `AwaitingReview`); `status`
    /// names the real state. Never a false success.
    NotDeliverable { status: TaskExecutionStatus },
    /// The execution raced beneath the `Working → AwaitingReview` CAS; the commit rolled back.
    ExecutionRaced,
}

/// The final atomic checkpoint of a worker delivery (KT-319 tranche 2). In ONE SQLite
/// transaction it (1) upserts the validated manifest for `(exec, attempt)` (idempotent),
/// (2) flips `Working → AwaitingReview` through the guarded, journaled CAS, (3) records
/// the queryable `review_requested` obligation carrying the targeted principal identity,
/// and (4) posts the principal-targeted review request in the parent room with ZERO
/// dispatch. Idempotent: an already-`AwaitingReview` execution that already has this
/// attempt's delivery short-circuits to `AlreadyDelivered`, and the review-request id is
/// deterministic so a resume never double-posts.
pub fn commit_delivery_checkpoint(
    conn: &Connection,
    input: &DeliveryCheckpoint,
) -> Result<DeliveryCheckpointOutcome> {
    use TaskExecutionStatus::*;
    let tx = conn.unchecked_transaction()?;
    let current: Option<(String, Option<String>)> = tx
        .query_row(
            "SELECT status, dispatch_job_id FROM task_executions WHERE id = ?1",
            params![input.exec_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((current, dispatch_job_id)) = current else {
        return Ok(DeliveryCheckpointOutcome::ExecutionRaced);
    };
    let dispatch_matches = match input.dispatch_expectation {
        DeliveryDispatchExpectation::Unconstrained => true,
        DeliveryDispatchExpectation::Exact(expected) => {
            dispatch_job_id.as_deref() == Some(expected)
        }
    };
    if !dispatch_matches {
        return Ok(DeliveryCheckpointOutcome::ExecutionRaced);
    }
    let status = TaskExecutionStatus::from_str(&current)?;

    match status {
        // Idempotent resume ONLY if this exact attempt already has a delivery row — a
        // fully-committed prior delivery. (A rolled-back partial never persists: the whole
        // step is one tx.) Any other AwaitingReview is a genuine "not deliverable".
        AwaitingReview
            if crate::db::worker_deliveries::get_delivery(
                &tx,
                input.exec_id,
                input.attempt_no,
            )?
            .is_some() =>
        {
            Ok(DeliveryCheckpointOutcome::AlreadyDelivered)
        }
        Working => {
            // (1) Persist the validated manifest (idempotent upsert on (exec, attempt)).
            crate::db::worker_deliveries::upsert_delivery(
                &tx,
                input.exec_id,
                input.attempt_no,
                input.head_sha,
                input.manifest_json,
            )?;
            // (2) Working → AwaitingReview (guarded + journaled). The CAS is the sole authority.
            let moved = transition_execution(
                &tx,
                input.exec_id,
                AwaitingReview,
                input.actor,
                serde_json::json!({ "phase": "delivered", "head_sha": input.head_sha }),
            )?;
            if !moved {
                return Ok(DeliveryCheckpointOutcome::ExecutionRaced);
            }
            // (3) The queryable review obligation, carrying the targeted principal identity
            // (DoD-3): a lost review-request notification is thus detectable, not deduced.
            record_execution_event(
                &tx,
                input.exec_id,
                "review_requested",
                None,
                None,
                input.actor,
                input.review_requested_changes.clone(),
            )?;
            // (4) Principal-targeted review request in the PARENT room, ZERO dispatch here (a
            // joined-CLI principal is woken by wait_for_peer, a native one by the API, KT-2507).
            //
            // KT-648 — a repeated delivery is short-circuited above, by the
            // `AwaitingReview` + existing-delivery arm: THAT is what makes this checkpoint
            // idempotent. The attempt guard in `reassign_execution_worker` is what keeps
            // the identity from repeating. Neither is the PRIMARY KEY, and a violation
            // here would not skip an insert — it would roll the transition, the manifest
            // and the obligation event back together and strand the execution in
            // `Working`. So should an unforeseen path still hand us a taken identity,
            // re-key THIS obligation: skipping would leave a stale `head_sha` standing as
            // the live obligation, and rewriting would edit a message we do not own.
            let mut review_request = input.review_request.clone();
            let identity_taken: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
                [&review_request.id],
                |row| row.get(0),
            )?;
            if identity_taken {
                // Counting the taken identities is not choosing a free one — gaps exist,
                // and anybody may hold any suffix. Walk the family instead. `taken` of
                // them are occupied, so among the `taken + 1` candidates `:r0..=:r{taken}`
                // at least one is free by construction: the search is finite and needs no
                // arbitrary cap that could turn into a permanent refusal.
                let taken: i64 = tx.query_row(
                    "SELECT COUNT(*) FROM messages WHERE id = ?1 OR id LIKE ?2",
                    params![&review_request.id, format!("{}:r%", review_request.id)],
                    |row| row.get(0),
                )?;
                let base = review_request.id.clone();
                let free = (0..=taken).find_map(|candidate| {
                    let id = format!("{base}:r{candidate}");
                    match tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
                        [&id],
                        |row| row.get::<_, bool>(0),
                    ) {
                        Ok(false) => Some(Ok(id)),
                        Ok(true) => None,
                        Err(error) => Some(Err(error)),
                    }
                });
                match free {
                    Some(Ok(id)) => review_request.id = id,
                    Some(Err(error)) => return Err(error.into()),
                    None => bail!(
                        "no free review-request identity under {base}: {taken} taken, \
                         which the pigeonhole above rules out"
                    ),
                }
            }
            let targets = [input.principal_target.clone()];
            crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
                &tx,
                input.parent_discussion_id,
                &review_request,
                &targets,
                &[],
                None,
            )?;
            tx.commit()?;
            Ok(DeliveryCheckpointOutcome::Delivered)
        }
        other => Ok(DeliveryCheckpointOutcome::NotDeliverable { status: other }),
    }
}

/// The findings hand-off delivered to the worker on `request_changes` (KT-319 DoD-4): a
/// structured message posted to the worker IN THE CHILD room and targeted to the worker.
/// A joined CLI is woken by `wait_for_peer`; a native worker uses this same message as the
/// trigger of its attempt-scoped durable dispatch. Its id is deterministic per
/// `(exec, attempt)` so a resume never double-posts.
pub struct ReviewFindingsDelivery<'a> {
    pub child_discussion_id: &'a str,
    pub message: &'a DiscussionMessage,
    pub worker_target: &'a MessageTarget,
}

/// The escalation solicitation posted to the PRINCIPAL in the parent room when the review
/// budget is exhausted (KT-319 DoD-6): `review_rounds` reached `max_review_rounds`, so instead
/// of re-offering another attempt the run pauses in `Escalated` and asks a human to decide.
/// Posted with ZERO dispatch: it asks a human, and the principal that requested the changes
/// reads the outcome in its own turn (a joined CLI through `wait_for_peer`). Deterministic id
/// per `(exec, attempt)` so a resume never double-posts.
pub struct EscalationDelivery<'a> {
    pub parent_discussion_id: &'a str,
    pub message: &'a DiscussionMessage,
    pub principal_target: &'a MessageTarget,
}

/// The CLI-worker re-offer posted when a request_changes stays UNDER the review budget
/// (KT-319 tranche 3b, DoD-9). The offer id is minted server-side FIRST so the pre-built
/// `control_message` embeds the exact id; the checkpoint opens the offer with that id and
/// posts the message inside ONE tx, so the message body and the offer row can never
/// disagree. New execution-scoped CLI workers remain in `origin_discussion_id`, while
/// `child_discussion_id` remains the durable task/evidence room. Legacy workers already
/// moved into the child may still use the same id for both fields.
pub struct ReworkReoffer<'a> {
    /// Pre-generated opaque offer id (embedded in `control_message`).
    pub offer_id: &'a str,
    /// The next attempt the re-offer opens (`exec.attempt_no + 1`).
    pub new_attempt_no: u32,
    /// The worker session the re-offer targets (this execution's exact CLI worker).
    pub target_cli_session_id: i64,
    /// The room that still owns the worker session and receives its control offer.
    pub origin_discussion_id: &'a str,
    /// The execution's durable task/evidence room.
    pub child_discussion_id: &'a str,
    /// Pre-built control-offer message (deterministic id per `(exec, new_attempt)`, embeds
    /// `offer_id`), posted to the worker in its owning room with ZERO dispatch.
    pub control_message: &'a DiscussionMessage,
    /// The exact `Cli` target the control offer is addressed to.
    pub control_target: &'a MessageTarget,
}

/// Native-worker reactivation committed with the review decision. Unlike a CLI
/// worker, a native worker has no joined session waiting on the child room: the
/// findings message must therefore own a fresh durable dispatch. Both ids are
/// minted before the checkpoint and are attempt-scoped, so a retry observes the
/// same atomic outcome instead of reviving a terminal dispatch from the prior
/// attempt.
pub struct NativeReworkDispatch<'a> {
    pub job_id: &'a str,
    pub dedupe_key: &'a str,
}

/// Inputs to [`commit_review_checkpoint`] — the atomic principal-decision step (KT-319
/// tranche 3a/3b). One SQLite transaction persists the ReviewDecision, then flips the
/// execution via [`transition_execution`] (guarded CAS + journal, never a bare UPDATE):
/// `AwaitingReview → Approved` for approve, or for request_changes bumps `review_rounds`,
/// posts the findings to the worker in the child, then EITHER escalates (budget exhausted)
/// OR re-activates the worker: `AwaitingReview → ChangesRequested`, bumps `attempt_no`,
/// cancel-first + opens the next re-offer, and parks `ChangesRequested → Blocked`
/// (awaiting_worker_acceptance). Nothing is visible until commit; any raced move rolls the
/// whole commit back.
pub struct ReviewCheckpoint<'a> {
    pub exec_id: &'a str,
    pub attempt_no: u32,
    pub verdict: ReviewVerdict,
    /// The full validated ReviewDecision v1 bytes (persisted for audit/history — DoD-2/8).
    pub decision_json: &'a str,
    /// request_changes only: the findings message posted to the worker in the child. `None`
    /// for approve (approve touches neither the child nor the worktree).
    pub findings: Option<ReviewFindingsDelivery<'a>>,
    /// request_changes only: the solicitation posted to the principal if the round bump reaches
    /// `max_review_rounds` (DoD-6). Built alongside `findings`; used only on the escalate branch.
    pub escalation: Option<EscalationDelivery<'a>>,
    /// request_changes only: the solicitation used INSTEAD of `escalation` when the campaign's
    /// token budget is spent (KT-1345). Falls back to `escalation` when absent.
    pub token_escalation: Option<EscalationDelivery<'a>>,
    /// request_changes below the budget only: the CLI re-offer that re-activates the worker
    /// for the next attempt (DoD-9). `None` for approve, for the escalate branch, and for a
    /// non-CLI worker (which uses `native_dispatch`).
    pub reactivation: Option<ReworkReoffer<'a>>,
    /// request_changes below the budget for a native worker: fresh durable
    /// dispatch triggered by the findings message. Mutually exclusive with
    /// `reactivation` (which is the joined-CLI handshake).
    pub native_dispatch: Option<NativeReworkDispatch<'a>>,
    /// approve only (KT-1291): `(dod_id, carried_to, evidence)` of the DoD items the
    /// principal carries to another ticket. They are detached INSIDE the checkpoint
    /// transaction, so a refused or failed checkpoint detaches nothing.
    pub carried_dod: &'a [(String, String, String)],
    pub actor: &'a OrchestrationActor,
}

/// The verdict of the review checkpoint.
pub enum ReviewCheckpointOutcome {
    /// approve refused (KT-1291): a carrier of a carried DoD item no longer qualifies.
    /// Nothing was persisted — no review, no detached item.
    DodCarryRefused(String),
    /// approve committed: the ReviewDecision is persisted and the execution is `Approved`.
    Approved,
    /// request_changes committed: decision persisted, `review_rounds` bumped, findings posted
    /// to the worker in the child, execution `ChangesRequested`.
    ChangesRequested,
    /// request_changes committed AND exhausted the review budget (`review_rounds` reached
    /// `max_review_rounds`): decision persisted, round bumped, execution `Escalated`, and the
    /// principal solicited in the parent room (DoD-6). No re-offer — a human decides.
    Escalated,
    /// The execution is not `AwaitingReview`; `status` names the real state (reachable only
    /// after the service's authz, so not an oracle). A sequential re-decide of an already
    /// decided attempt lands here — no duplicate review, no duplicate transition (DoD-8).
    NotReviewable { status: TaskExecutionStatus },
    /// The execution raced beneath the review CAS (a concurrent decider won); the commit
    /// rolled back so neither the review row nor the transition persisted (DoD-8).
    ExecutionRaced,
}

/// Hand an execution back to its worker for `next_attempt`, in the caller's
/// transaction. A CLI worker gets a fresh control offer and the execution parks
/// `Blocked` (`awaiting_worker_acceptance`) until it re-accepts; a native worker
/// gets the dispatch its findings message already owns and the execution goes
/// back to `Working`. A reviewer's `request_changes` and an integration
/// send-back both re-activate the worker through this one path, so neither can
/// leave a `ChangesRequested` row that nobody works.
///
/// The caller has already moved the execution to `ChangesRequested` and bumped
/// its attempt. `Ok(false)` means the row moved beneath the caller: roll back.
fn reactivate_worker(
    tx: &Connection,
    exec_id: &str,
    actor: &OrchestrationActor,
    next_attempt: u32,
    reactivation: Option<&ReworkReoffer<'_>>,
    native_dispatch: Option<&NativeReworkDispatch<'_>>,
    native_jobs: &[crate::db::agent_dispatch::AgentDispatchJob],
) -> Result<bool> {
    use TaskExecutionStatus::*;
    if let Some(re) = reactivation {
        // Cancel-first (DoD-9): no live offer of this execution may survive, so the
        // re-offer can only `Opened` — never `SessionCommittedElsewhere` onto itself.
        crate::db::worker_offers::cancel_live_offers_for_execution(tx, exec_id)?;
        // Open the re-offer with the pre-minted id the control message already embeds,
        // targeting the exact worker session. Its owning principal room receives the
        // control turn while the child remains the execution's task/evidence room.
        let new_offer = crate::db::worker_offers::NewWorkerOffer {
            id: Some(re.offer_id),
            task_execution_id: exec_id,
            attempt_no: re.new_attempt_no,
            target_cli_session_id: re.target_cli_session_id,
            origin_discussion_id: re.origin_discussion_id,
            child_discussion_id: re.child_discussion_id,
            expires_at: None,
            offer_message_id: None,
            reason: None,
        };
        let (reason, code) = match crate::db::worker_offers::open_worker_offer(tx, &new_offer)? {
            crate::db::worker_offers::OpenOutcome::Opened(offer) => {
                if offer.offer_message_id.is_none() {
                    let targets = [re.control_target.clone()];
                    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
                        tx,
                        re.origin_discussion_id,
                        re.control_message,
                        &targets,
                        &[],
                        None,
                    )?;
                    crate::db::worker_offers::set_offer_message(
                        tx,
                        &offer.id,
                        &re.control_message.id,
                    )?;
                }
                (
                    "awaiting_worker_acceptance".to_string(),
                    BlockedReasonCode::AwaitingWorkerAcceptance,
                )
            }
            // Defensive: cancel-first rules out a self-clash, so this only fires if
            // the session is committed to ANOTHER execution — park with the naming
            // code so a human can re-offer / pick a native worker.
            crate::db::worker_offers::OpenOutcome::SessionCommittedElsewhere { blocking } => (
                format!(
                    "worker session already committed to execution {} (attempt {}) — \
                         cancel this execution, then launch the task with another worker",
                    blocking.task_execution_id, blocking.attempt_no
                ),
                BlockedReasonCode::WorkerSessionCommittedElsewhere,
            ),
        };
        // Re-enter the provisioning handshake, THEN park Blocked — the EXACT mirror of
        // the initial handshake (`ChangesRequested → Provisioning → Blocked`). This
        // makes `blocked_from = Provisioning` (already in the frozen-127 CHECK domain),
        // so the re-accept resumes through Provisioning with no new schema.
        if !transition_execution(
            tx,
            exec_id,
            Provisioning,
            actor,
            serde_json::json!({ "phase": "rework_reprovision", "attempt": re.new_attempt_no }),
        )? {
            return Ok(false);
        }
        // Provisioning → Blocked(reason, code). The worker re-accepts the control offer to
        // resume (that accept routes to commit_cli_rework_checkpoint). The acceptance
        // window is a VISIBLE, coded Blocked — never a silent wait.
        if !block_execution(tx, exec_id, actor, &reason, Some(code))? {
            return Ok(false);
        }
    } else if let Some(native) = native_dispatch {
        let [job] = native_jobs else {
            bail!(
                "native rework checkpoint expected exactly one dispatch, got {}",
                native_jobs.len()
            );
        };
        if job.id != native.job_id {
            bail!("native rework dispatch resolved to a stale dedupe job");
        }
        attach_execution_dispatch(tx, exec_id, &job.id)?;
        if !transition_execution(
            tx,
            exec_id,
            Working,
            actor,
            serde_json::json!({
                "phase": "native_rework",
                "attempt": next_attempt,
                "dispatch_job_id": job.id,
            }),
        )? {
            return Ok(false);
        }
    }
    Ok(true)
}

/// The final atomic checkpoint of a principal review (KT-319 tranche 3a). In ONE SQLite
/// transaction it (1) upserts the validated ReviewDecision for `(exec, attempt)` (idempotent),
/// then (2) for approve flips `AwaitingReview → Approved`; for request_changes bumps
/// `review_rounds`, posts the findings to the worker in the child (ZERO dispatch, sub-disc +
/// worktree untouched — DoD-4), and flips `AwaitingReview → ChangesRequested`. Every flip
/// goes through the guarded, journaled CAS ([`transition_execution`]) — never a bare status
/// UPDATE. A concurrent decider that loses the CAS rolls back with nothing persisted.
pub fn commit_review_checkpoint(
    conn: &Connection,
    input: &ReviewCheckpoint,
) -> Result<ReviewCheckpointOutcome> {
    use TaskExecutionStatus::*;
    let tx = conn.unchecked_transaction()?;
    let row: Option<(String, i64, i64)> = tx
        .query_row(
            // The lane may have returned to AwaitingReview on a later
            // attempt while the principal's verification was running.
            "SELECT status, review_rounds, max_review_rounds FROM task_executions
             WHERE id = ?1 AND attempt_no = ?2",
            params![input.exec_id, input.attempt_no],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((current, review_rounds, max_review_rounds)) = row else {
        return Ok(ReviewCheckpointOutcome::ExecutionRaced);
    };
    let status = TaskExecutionStatus::from_str(&current)?;
    if status != AwaitingReview {
        // A committed review always leaves AwaitingReview (Approved/ChangesRequested), so a
        // sequential re-decide lands here — the status gate is the idempotency guard.
        return Ok(ReviewCheckpointOutcome::NotReviewable { status });
    }

    // (1) Persist the validated decision (idempotent upsert on (exec, attempt)).
    let decision_str = match input.verdict {
        ReviewVerdict::Approve => "approve",
        ReviewVerdict::RequestChanges => "request_changes",
    };
    crate::db::worker_reviews::upsert_review(
        &tx,
        input.exec_id,
        input.attempt_no,
        decision_str,
        input.decision_json,
    )?;

    match input.verdict {
        ReviewVerdict::Approve => {
            // (1b) KT-1291 — carried DoD items leave the task in this same
            // transaction: a refusal, a lost CAS or a failed write below rolls
            // them back with the review row.
            if !input.carried_dod.is_empty() {
                let task_id: String = tx.query_row(
                    "SELECT task_id FROM task_executions WHERE id = ?1",
                    params![input.exec_id],
                    |r| r.get(0),
                )?;
                if let Some(detail) = crate::db::planning::carry_dod_items(
                    &tx,
                    &task_id,
                    input.exec_id,
                    input.carried_dod,
                    input.actor,
                )? {
                    return Ok(ReviewCheckpointOutcome::DodCarryRefused(detail));
                }
            }
            // (2) AwaitingReview → Approved (guarded CAS + journal; the CAS is the sole
            // anti-race authority). Approved is NOT terminal: KT-320 resumes it to
            // Integrating.
            let moved = transition_execution(
                &tx,
                input.exec_id,
                Approved,
                input.actor,
                serde_json::json!({
                    "phase": "reviewed",
                    "verdict": "approve",
                    "attempt": input.attempt_no,
                }),
            )?;
            if !moved {
                return Ok(ReviewCheckpointOutcome::ExecutionRaced);
            }
            tx.commit()?;
            Ok(ReviewCheckpointOutcome::Approved)
        }
        ReviewVerdict::RequestChanges => {
            // (2a) Record this review round (a counter, not a status — transition_execution owns
            // status; this scoped UPDATE never touches `status`).
            tx.execute(
                "UPDATE task_executions SET review_rounds = review_rounds + 1 WHERE id = ?1",
                params![input.exec_id],
            )?;
            let new_rounds = review_rounds + 1;

            // (2b) Budget gate (DoD-6): `max_review_rounds` is the number of review rounds the
            // run is CONFIGURED to allow — a run set to N must deliver N rounds, so the budget is
            // exhausted only ONCE a request_changes pushes `review_rounds` PAST it (`>`, not `>=`;
            // `max = N` gives N re-offers, escalates on the N+1-th). At/under the cap it
            // re-activates the worker; past it, it pauses in `Escalated` and solicits a human.
            //
            // (2b') The campaign's token budget is the OTHER stop (KT-1345): it is authoritative
            // whatever the round limit, including "unlimited", so a spent budget escalates here
            // too, with its own durable reason, instead of scheduling another correction.
            let token_stop = execution_token_budget_stop(&tx, input.exec_id)?;
            if new_rounds > max_review_rounds || token_stop.is_some() {
                let reason = if token_stop.is_some() {
                    TOKEN_BUDGET_EXHAUSTED
                } else {
                    "review_budget_exhausted"
                };
                let token_json = token_stop.map(|stop| stop.json());
                // AwaitingReview → Escalated (the generalized budget escape, ADR §3).
                let moved = transition_execution(
                    &tx,
                    input.exec_id,
                    Escalated,
                    input.actor,
                    serde_json::json!({
                        "phase": "reviewed",
                        "verdict": "request_changes",
                        "attempt": input.attempt_no,
                        "escalation": reason,
                        "review_rounds": new_rounds,
                        "max_review_rounds": max_review_rounds,
                        "token_budget": token_json,
                    }),
                )?;
                if !moved {
                    return Ok(ReviewCheckpointOutcome::ExecutionRaced);
                }
                let escalation = if token_stop.is_some() {
                    input
                        .token_escalation
                        .as_ref()
                        .or(input.escalation.as_ref())
                } else {
                    input.escalation.as_ref()
                }
                .expect("request_changes requires an escalation delivery");
                // Auditable, queryable obligation: the `escalated` event names the TARGETED
                // principal identity, so a lost solicitation is detectable, not deduced (mirrors
                // the delivery path's `review_requested`).
                record_execution_event(
                    &tx,
                    input.exec_id,
                    "escalated",
                    None,
                    None,
                    input.actor,
                    serde_json::json!({
                        "reason": reason,
                        "review_rounds": new_rounds,
                        "max_review_rounds": max_review_rounds,
                        "token_budget": token_json,
                        "attempt": input.attempt_no,
                        "principal_discussion_id": escalation.parent_discussion_id,
                        "principal_target": escalation.principal_target,
                    }),
                )?;
                // Durable solicitation to the principal in the PARENT room, ZERO dispatch.
                let targets = [escalation.principal_target.clone()];
                crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
                    &tx,
                    escalation.parent_discussion_id,
                    escalation.message,
                    &targets,
                    &[],
                    None,
                )?;
                tx.commit()?;
                return Ok(ReviewCheckpointOutcome::Escalated);
            }

            // (2c') KT-2125 — the rework works to the task's CURRENT Definition of Done. A DoD
            // edit made while this delivery was under review (a missing item, a live check)
            // is adopted here, in the same transaction as the findings that name it: the
            // rework brief lists it, and the next delivery is not refused for it.
            let task_id: String = tx.query_row(
                "SELECT task_id FROM task_executions WHERE id = ?1",
                params![input.exec_id],
                |r| r.get(0),
            )?;
            if let Some(task) = crate::db::planning::get_task(&tx, &task_id)? {
                let dod_ids = task
                    .definition_of_done
                    .iter()
                    .map(|item| item.id.clone())
                    .collect::<Vec<_>>();
                readopt_dod_snapshot(
                    &tx,
                    input.exec_id,
                    &dod_ids,
                    false,
                    "review_request_changes",
                    input.actor,
                )?;
            }

            // (2c) Below the cap: hand the findings to the worker in the CHILD. A joined CLI
            // wakes through wait_for_peer (zero dispatch); a native worker needs a fresh,
            // attempt-scoped durable dispatch in this same checkpoint.
            let findings = input
                .findings
                .as_ref()
                .expect("request_changes requires a findings delivery");
            let targets = [findings.worker_target.clone()];
            let native_specs = input.native_dispatch.as_ref().map(|native| {
                let agent_override = match findings.worker_target.kind {
                    MessageTargetKind::Agent => Some(&findings.worker_target.agent_type),
                    _ => None,
                };
                [crate::db::discussions::UserDispatchSpec {
                    job_id: native.job_id,
                    agent_override,
                    dedupe_key: Some(native.dedupe_key),
                    connection_id: None,
                }]
            });
            let (_sort_order, native_jobs) =
                crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
                    &tx,
                    findings.child_discussion_id,
                    findings.message,
                    &targets,
                    native_specs
                        .as_ref()
                        .map(|specs| specs.as_slice())
                        .unwrap_or(&[]),
                    None,
                )?;

            // KT-619 — `request_changes` is a steering event, not merely a
            // message: the delivery did not pass, and the room needs that
            // findable without re-reading the thread. Same transaction as the
            // message it attaches to, so the card exists iff the verdict was
            // recorded. The worker's own delivery report is NOT reclassified.
            let reference: Option<i64> = tx
                .query_row(
                    "SELECT t.task_number \
                     FROM task_executions e \
                     JOIN planning_tasks t ON t.id = e.task_id \
                     WHERE e.id = ?1",
                    [input.exec_id],
                    |row| row.get(0),
                )
                .optional()?;
            let reference = reference.map(|n| format!("KT-{n}")).unwrap_or_default();
            let lang = execution_room_lang(&tx, input.exec_id);
            crate::db::discussion_important::publish_steering_card(
                &tx,
                findings.child_discussion_id,
                &findings.message.id,
                crate::db::discussion_important::SteeringCard {
                    category: crate::db::discussion_important::ImportantCategory::BlockingAlert,
                    dedup_key: &format!(
                        "orch.review.changes.{}.{}",
                        input.exec_id, input.attempt_no
                    ),
                    title: &lang.pick(
format!(
                            "{reference} — changements demandés (tour {})",
                            input.attempt_no
                        ),
format!(
                            "{reference} — changes requested (round {})",
                            input.attempt_no
                        ),
format!(
                            "{reference} — cambios solicitados (ronda {})",
                            input.attempt_no
                        ),
format!(
                            "{reference} — 已请求修改（第 {} 轮）",
                            input.attempt_no
                        ),
),
                    highlight: lang.pick(
                        "La revue a renvoyé le tour livré : il ne passe pas en l'état.",
                        "The review sent the delivered round back: it does not pass as is.", "La revisión devolvió la ronda entregada: no pasa tal como está.", "审查退回了已交付的这一轮：按现状无法通过。",
                    ),
                    impact: lang.pick(
                        "La livraison n'est pas intégrée ; le worktree et la sous-discussion \
                         restent ouverts pour la correction.",
                        "The delivery is not integrated; the worktree and the sub-discussion \
                         stay open for the fix.", "La entrega no se integra; el worktree y la subdiscusión siguen abiertos para la corrección.", "该交付未被集成；工作树和子讨论保持打开以便修复。",
                    ),
                    // Somebody owes something here, and it is not a human.
                    action_required: crate::db::discussion_important::ImportantAction::owed(
                        lang.pick(
                            "Corriger les points de revue dans ce worktree, puis re-livrer via \
                             `task_exec_deliver`",
                            "Fix the review points in this worktree, then re-deliver through \
                             `task_exec_deliver`", "Corregir los puntos de revisión en este worktree y volver a entregar con `task_exec_deliver`", "在此工作树中修复审查意见，然后通过 `task_exec_deliver` 重新交付",
                        ),
                        "Worker",
                    ),
                    references: crate::db::discussion_important::ImportantReferences {
                        task_ref: (!reference.is_empty()).then(|| reference.clone()),
                        execution_id: Some(input.exec_id.to_string()),
                        ..Default::default()
                    },
                },
                &findings.message.timestamp.to_rfc3339(),
            )?;
            // (2d) AwaitingReview → ChangesRequested (guarded CAS + journal).
            let moved = transition_execution(
                &tx,
                input.exec_id,
                ChangesRequested,
                input.actor,
                serde_json::json!({
                    "phase": "reviewed",
                    "verdict": "request_changes",
                    "attempt": input.attempt_no,
                }),
            )?;
            if !moved {
                return Ok(ReviewCheckpointOutcome::ExecutionRaced);
            }

            // Every accepted rework is a distinct attempt. This must happen for native workers
            // too: recovery and dispatch dedupe keys are attempt-scoped, and reusing the reviewed
            // attempt would silently resolve to its already-Completed job after a restart.
            tx.execute(
                "UPDATE task_executions SET attempt_no = attempt_no + 1, updated_at = ?2 WHERE id = ?1",
                params![input.exec_id, Utc::now().to_rfc3339()],
            )?;

            // (2e) Re-activate the worker for the next attempt (DoD-9), atomically with the
            // decision above — a crash re-runs the whole request_changes cleanly (nothing was
            // AwaitingReview-committed).
            if !reactivate_worker(
                &tx,
                input.exec_id,
                input.actor,
                input.attempt_no + 1,
                input.reactivation.as_ref(),
                input.native_dispatch.as_ref(),
                &native_jobs,
            )? {
                return Ok(ReviewCheckpointOutcome::ExecutionRaced);
            }

            tx.commit()?;
            Ok(ReviewCheckpointOutcome::ChangesRequested)
        }
    }
}

/// An approved delivery the integration handed back (KT-862): a merge conflict or
/// a red validation on the candidate. The caller builds every message so the whole
/// hand-back — status, attempt, worker brief, re-activation and principal notice —
/// commits in ONE transaction: no half-sent rework can leave a `ChangesRequested`
/// row nobody works and nobody knows about.
pub struct IntegrationRework<'a> {
    pub exec_id: &'a str,
    /// The attempt the execution is on; the rework opens the next one.
    pub from_attempt: u32,
    /// The current worker cannot run the Git commands required by a merge conflict.
    pub needs_git_worker: bool,
    /// KT-2239 — the status the row must still be in, checked in the same
    /// transaction, so a hold a resume took meanwhile is never sent back mid-validation.
    pub from_status: Option<TaskExecutionStatus>,
    /// One line naming the cause. Journaled, and quoted on both cards.
    pub reason: &'a str,
    /// The worktree HEAD the worker is sent back with. A later re-validation is
    /// only "the same candidate" while the worktree still points here.
    pub head_sha: Option<&'a str>,
    /// The worker's task room and the message that hands it the failure.
    pub child_discussion_id: &'a str,
    pub worker_message: &'a DiscussionMessage,
    pub worker_target: &'a MessageTarget,
    /// The notice for the principal room. It is addressed to the principal that
    /// approved (the pinned session, else the room's agent).
    pub principal_message: &'a DiscussionMessage,
    pub reactivation: Option<ReworkReoffer<'a>>,
    pub native_dispatch: Option<NativeReworkDispatch<'a>>,
    pub actor: &'a OrchestrationActor,
}

/// The verdict of [`commit_integration_rework`].
#[derive(Debug, PartialEq, Eq)]
pub enum IntegrationReworkOutcome {
    /// Committed: the execution is on its next attempt, the worker was re-activated
    /// with the failure and the principal room was told.
    Reworked,
    /// The row moved beneath the caller (another integration or a cancel won); the
    /// commit rolled back and nothing was sent.
    ExecutionRaced,
}

/// Journal action of an integration send-back. The re-validation guard reads it
/// back to prove the execution really was sent back, and by which worktree HEAD.
pub const INTEGRATION_REWORKED: &str = "integration_reworked";

/// Send an approved delivery back to its worker (KT-862). One transaction:
/// `Integrating`/`Validating → ChangesRequested`, the attempt bump, the journal
/// event, the failure handed to the worker in its room, the worker re-activated
/// (CLI re-offer or native dispatch — the same handshake a reviewer's
/// `request_changes` uses) and a notice addressed to the principal that approved.
/// The branch, the worktree and the task are untouched.
pub fn commit_integration_rework(
    conn: &Connection,
    input: &IntegrationRework,
) -> Result<IntegrationReworkOutcome> {
    let tx = conn.unchecked_transaction()?;
    let Some(execution) = get_task_execution(&tx, input.exec_id)? else {
        return Ok(IntegrationReworkOutcome::ExecutionRaced);
    };
    if execution.attempt_no != input.from_attempt
        || input
            .from_status
            .is_some_and(|required| execution.status != required)
    {
        return Ok(IntegrationReworkOutcome::ExecutionRaced);
    }
    let next_attempt = input.from_attempt + 1;
    if !transition_execution(
        &tx,
        input.exec_id,
        TaskExecutionStatus::ChangesRequested,
        input.actor,
        serde_json::json!({
            "reason": input.reason,
            "from_attempt": input.from_attempt,
            "to_attempt": next_attempt,
        }),
    )? {
        return Ok(IntegrationReworkOutcome::ExecutionRaced);
    }
    // An approved attempt already owns both a delivery/review row and the
    // deterministic `orch-review-request:<exec>:<attempt>` message. Reusing that
    // attempt after a candidate conflict or failed validation makes the next
    // otherwise-valid delivery collide with the old message primary key. An
    // integration rework is a distinct worker attempt, just like an explicit
    // request_changes review, so advance it in the same durable checkpoint.
    tx.execute(
        "UPDATE task_executions SET attempt_no = attempt_no + 1, updated_at = ?2 WHERE id = ?1",
        params![input.exec_id, Utc::now().to_rfc3339()],
    )?;

    let task_number: Option<i64> = tx
        .query_row(
            "SELECT task_number FROM planning_tasks WHERE id = ?1",
            [&execution.task_id],
            |row| row.get(0),
        )
        .optional()?;
    let reference = task_number.map(|n| format!("KT-{n}")).unwrap_or_default();
    let principal = crate::db::discussions::get_discussion(&tx, &execution.parent_discussion_id)?;
    let lang = principal
        .as_ref()
        .map(|discussion| RoomLang::from_code(&discussion.language))
        .unwrap_or_default();
    let principal_target = match &principal {
        Some(discussion) => Some(principal_notice_target(
            &tx,
            input.exec_id,
            discussion.agent.clone(),
        )?),
        None => None,
    };
    record_execution_event(
        &tx,
        input.exec_id,
        INTEGRATION_REWORKED,
        None,
        None,
        input.actor,
        serde_json::json!({
            "reason": input.reason,
            "head_sha": input.head_sha,
            "needs_git_worker": input.needs_git_worker,
            "from_attempt": input.from_attempt,
            "to_attempt": next_attempt,
            "principal_discussion_id": execution.parent_discussion_id,
            "principal_target": principal_target,
        }),
    )?;

    if input.needs_git_worker {
        // Leave the new attempt available for reassignment. Dispatching the same
        // HTTP worker here consumes a turn without giving it a way to merge.
        let fix = lang.pick(
            "Réaffectez cette tâche à un worker disposant de Git avec `task_exec_reassign`.",
            "Reassign this task to a worker with Git access using `task_exec_reassign`.",
            "Reasigna esta tarea a un worker con acceso a Git con `task_exec_reassign`.",
            "请使用 `task_exec_reassign` 将此任务重新分配给可使用 Git 的 worker。",
        );
        record_execution_event(
            &tx,
            input.exec_id,
            "integration_refused",
            None,
            None,
            input.actor,
            serde_json::json!({"reason":input.reason,"fix":fix,"parked":"ChangesRequested"}),
        )?;
        announce_integration_refusal(
            &tx,
            &execution,
            TaskExecutionStatus::ChangesRequested,
            input.reason,
            fix,
            Utc::now(),
            false,
        )?;
        tx.commit()?;
        return Ok(IntegrationReworkOutcome::Reworked);
    }

    // The failure, handed to the worker in its own room (the CLI worker reads this
    // very message as its instructions when it re-accepts).
    let worker_targets = [input.worker_target.clone()];
    let native_specs = input.native_dispatch.as_ref().map(|native| {
        let agent_override = match input.worker_target.kind {
            MessageTargetKind::Agent => Some(&input.worker_target.agent_type),
            _ => None,
        };
        [crate::db::discussions::UserDispatchSpec {
            job_id: native.job_id,
            agent_override,
            dedupe_key: Some(native.dedupe_key),
            connection_id: None,
        }]
    });
    let (_sort_order, native_jobs) =
        crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
            &tx,
            input.child_discussion_id,
            input.worker_message,
            &worker_targets,
            native_specs
                .as_ref()
                .map(|specs| specs.as_slice())
                .unwrap_or(&[]),
            None,
        )?;
    // KT-2239 — redacted before the cut: a token cut in two would escape the patterns.
    let reason_line: String = crate::core::redact::redact_stored_text(input.reason)
        .chars()
        .take(300)
        .collect();
    crate::db::discussion_important::publish_steering_card(
        &tx,
        input.child_discussion_id,
        &input.worker_message.id,
        crate::db::discussion_important::SteeringCard {
            category: crate::db::discussion_important::ImportantCategory::BlockingAlert,
            dedup_key: &format!("orch.integration.rework.{}.{next_attempt}", input.exec_id),
            title: &format!(
                "{reference} — {}",
                lang.pick("renvoyé par l'intégration", "sent back by the integration", "devuelto por la integración", "被集成退回")
            ),
            highlight: &lang.pick(
format!("La livraison approuvée n'a pas passé l'intégration : {reason_line}"),
format!("The approved delivery did not pass the integration: {reason_line}"),
format!("La entrega aprobada no pasó la integración: {reason_line}"),
format!("已批准的交付未能通过集成：{reason_line}"),
),
            impact: lang.pick(
                "La livraison n'est pas intégrée ; le worktree et la sous-discussion \
                 restent ouverts pour la correction.",
                "The delivery is not integrated; the worktree and the sub-discussion \
                 stay open for the fix.", "La entrega no se integra; el worktree y la subdiscusión siguen abiertos para la corrección.", "该交付未被集成；工作树和子讨论保持打开以便修复。",
            ),
            action_required: crate::db::discussion_important::ImportantAction::owed(
                lang.pick(
                    "Corriger dans ce worktree, puis re-livrer via `task_exec_deliver`",
                    "Fix in this worktree, then re-deliver through `task_exec_deliver`", "Corregir en este worktree y volver a entregar con `task_exec_deliver`", "在此工作树中修复，然后通过 `task_exec_deliver` 重新交付",
                ),
                "Worker",
            ),
            references: crate::db::discussion_important::ImportantReferences {
                task_ref: (!reference.is_empty()).then(|| reference.clone()),
                execution_id: Some(input.exec_id.to_string()),
                ..Default::default()
            },
        },
        &input.worker_message.timestamp.to_rfc3339(),
    )?;

    // The notice for the principal that approved: a rework it did not ask for is
    // exactly what it must not learn by polling.
    if let Some(target) = principal_target.as_ref() {
        crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
            &tx,
            &execution.parent_discussion_id,
            input.principal_message,
            std::slice::from_ref(target),
            &[],
            None,
        )?;
        crate::db::discussion_important::publish_steering_card(
            &tx,
            &execution.parent_discussion_id,
            &input.principal_message.id,
            crate::db::discussion_important::SteeringCard {
                category: crate::db::discussion_important::ImportantCategory::BlockingAlert,
                dedup_key: &format!("orch.integration.reworked.{}.{next_attempt}", input.exec_id),
                title: &format!(
                    "{reference} — {}",
                    lang.pick(
                        "intégration renvoyée au worker",
                        "integration sent back to the worker"
                    , "integración devuelta al worker", "集成已退回给 worker")
                ),
                highlight: &lang.pick(
format!(
                        "{reference} est approuvée mais l'intégration l'a renvoyée au worker : \
                         {reason_line}"
                    ),
format!(
                        "{reference} is approved but the integration sent it back to the \
                         worker: {reason_line}"
                    ),
format!(
                        "{reference} está aprobada, pero la integración la devolvió al \
                         worker: {reason_line}"
                    ),
format!(
                        "{reference} 已获批准，但集成将其退回给了 worker：{reason_line}"
                    ),
),
                impact: lang.pick(
                    "La branche cible n'avance pas ; le worker est relancé avec la sortie \
                     de l'échec.",
                    "The target branch does not advance; the worker is relaunched with the \
                     failure output.", "La rama de destino no avanza; el worker se relanza con la salida del fallo.", "目标分支不会前进；worker 会带着失败输出重新启动。",
                ),
                action_required: crate::db::discussion_important::ImportantAction::owed(
                    lang.pick(
                        "Attendre la re-livraison ; si l'échec ne vient pas de la livraison, \
                         relancer les mêmes validations avec `task_exec_resume`",
                        "Wait for the re-delivery; if the failure does not come from the \
                         delivery, rerun the same validations with `task_exec_resume`", "Esperar la nueva entrega; si el fallo no viene de la entrega, volver a lanzar las mismas validaciones con `task_exec_resume`", "等待重新交付；如果失败并非由交付引起，请用 `task_exec_resume` 重新运行相同的验证",
                    ),
                    "Principal",
                ),
                references: crate::db::discussion_important::ImportantReferences {
                    task_ref: (!reference.is_empty()).then(|| reference.clone()),
                    execution_id: Some(input.exec_id.to_string()),
                    ..Default::default()
                },
            },
            &input.principal_message.timestamp.to_rfc3339(),
        )?;
    }

    if !reactivate_worker(
        &tx,
        input.exec_id,
        input.actor,
        next_attempt,
        input.reactivation.as_ref(),
        input.native_dispatch.as_ref(),
        &native_jobs,
    )? {
        return Ok(IntegrationReworkOutcome::ExecutionRaced);
    }
    tx.commit()?;
    Ok(IntegrationReworkOutcome::Reworked)
}

/// An approval the principal can take back after an integration send-back
/// (KT-862): the failure was recorded against a delivery the principal approved,
/// and nothing has replaced that delivery since.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestorableApproval {
    /// The attempt whose delivery was approved.
    pub approved_attempt: u32,
    /// Why the integration sent it back.
    pub reason: String,
    /// The worktree HEAD the worker was sent back with. Re-validating is only
    /// "the same candidate" while the worktree still points here.
    pub head_sha: Option<String>,
}

/// Is `execution` an integration send-back whose approved delivery is intact?
///
/// Three facts, all read from durable rows: the latest send-back is the one the
/// execution is still on, no delivery exists for the current attempt (the worker
/// has not answered the rework), and the latest delivery is the one the principal
/// approved. Only then may the approval come back without a new delivery.
pub fn restorable_approval(
    conn: &Connection,
    execution: &TaskExecution,
) -> Result<Option<RestorableApproval>> {
    let latest: Option<String> = conn
        .query_row(
            "SELECT changes_json FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 \
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![execution.id, INTEGRATION_REWORKED],
            |row| row.get(0),
        )
        .optional()?;
    let Some(latest) = latest else {
        return Ok(None);
    };
    let sent_back: serde_json::Value = serde_json::from_str(&latest)?;
    if sent_back["to_attempt"].as_u64() != Some(u64::from(execution.attempt_no)) {
        return Ok(None);
    }
    if crate::db::worker_deliveries::get_delivery(conn, &execution.id, execution.attempt_no)?
        .is_some()
    {
        return Ok(None);
    }
    let deliveries = crate::db::worker_deliveries::list_deliveries(conn, &execution.id)?;
    let reviews = crate::db::worker_reviews::list_reviews(conn, &execution.id)?;
    let (Some(delivery), Some(review)) = (deliveries.last(), reviews.last()) else {
        return Ok(None);
    };
    if delivery.attempt_no != review.attempt_no
        || review.decision != "approve"
        || delivery.attempt_no >= execution.attempt_no
    {
        return Ok(None);
    }
    Ok(Some(RestorableApproval {
        approved_attempt: delivery.attempt_no,
        reason: sent_back["reason"].as_str().unwrap_or_default().to_string(),
        head_sha: sent_back["head_sha"].as_str().map(str::to_string),
    }))
}

/// The verdict of [`reopen_approval_after_rework`].
#[derive(Debug, PartialEq, Eq)]
pub enum ReopenOutcome {
    /// The execution is `Approved` again; its worker's dispatch, if it had one, is cancelled.
    Reopened {
        from: TaskExecutionStatus,
        approval: RestorableApproval,
    },
    /// Not an integration send-back with an intact approved delivery (the worker
    /// has already re-delivered, or the execution was never sent back).
    NotRestorable,
    /// The row moved beneath the caller; nothing changed.
    ExecutionRaced,
}

/// Take an integration send-back back (KT-862): the principal established that
/// the failure did not come from the delivery, so the approved delivery goes
/// through the integration again on the same candidate, without a new delivery.
///
/// In one savepoint: the re-activated worker is stood down (its dispatch and any
/// live control offer cancelled), the execution returns to `Approved` through the
/// guarded transitions and the decision is journaled. The attempt is NOT
/// rewound: attempts stay monotonic, so a later send-back cannot collide with the
/// attempt-scoped messages and dispatch keys of the first one.
pub fn reopen_approval_after_rework(
    conn: &Connection,
    exec_id: &str,
    actor: &OrchestrationActor,
) -> Result<ReopenOutcome> {
    use TaskExecutionStatus::*;
    in_savepoint(conn, |conn| {
        let Some(execution) = get_task_execution(conn, exec_id)? else {
            return Ok(ReopenOutcome::ExecutionRaced);
        };
        // A Provisioning-origin hold (a CLI worker that has not re-accepted) first
        // resumes to its origin: `Blocked` never jumps straight to `Approved`.
        let path: &[TaskExecutionStatus] = match execution.status {
            Working | Provisioning => &[Approved],
            Blocked if execution.blocked_from_status == Some(Provisioning) => {
                &[Provisioning, Approved]
            }
            ChangesRequested => &[Working, Approved],
            _ => return Ok(ReopenOutcome::NotRestorable),
        };
        let Some(approval) = restorable_approval(conn, &execution)? else {
            return Ok(ReopenOutcome::NotRestorable);
        };
        if let (Some(child), Some(job)) = (
            execution.sub_discussion_id.as_deref(),
            execution.dispatch_job_id.as_deref(),
        ) {
            crate::db::agent_dispatch::cancel_for_discussion_by_id(conn, child, job)?;
        }
        crate::db::worker_offers::cancel_live_offers_for_execution(conn, exec_id)?;
        for step in path {
            if !transition_execution(
                conn,
                exec_id,
                *step,
                actor,
                serde_json::json!({
                    "phase": "integration_revalidation",
                    "attempt": execution.attempt_no,
                }),
            )? {
                // Roll the stood-down worker back too: nothing half-reopened.
                bail!("execution moved while its approval was being restored");
            }
        }
        record_execution_event(
            conn,
            exec_id,
            "integration_revalidation",
            None,
            None,
            actor,
            serde_json::json!({
                "from": execution.status.as_str(),
                "attempt": execution.attempt_no,
                "approved_attempt": approval.approved_attempt,
                "reason": approval.reason,
            }),
        )?;
        Ok(ReopenOutcome::Reopened {
            from: execution.status,
            approval,
        })
    })
}

/// The interrogeable review obligation (KT-319 DoD-3): every execution AWAITING a review
/// from the principal of `parent_discussion_id`. The durable `AwaitingReview` state IS the
/// queryable obligation, so a lost review-request notification is detectable rather than
/// merely deduced.
pub fn list_reviews_due_for_discussion(
    conn: &Connection,
    parent_discussion_id: &str,
) -> Result<Vec<TaskExecution>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {EXEC_COLS} FROM task_executions \
         WHERE parent_discussion_id = ?1 AND status = ?2 \
         ORDER BY created_at ASC, rowid ASC"
    ))?;
    let rows = stmt
        .query_map(
            params![
                parent_discussion_id,
                TaskExecutionStatus::AwaitingReview.as_str()
            ],
            row_to_execution,
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// `Done` is more than a structurally legal state edge: it is the proof that the
/// exact candidate landed and every configured validation passed for that same
/// SHA. Keep this guard in the shared transition primitive so a future backend
/// caller cannot bypass the integration saga accidentally.
fn assert_execution_can_finish(conn: &Connection, exec_id: &str) -> Result<()> {
    let execution = get_task_execution(conn, exec_id)?
        .ok_or_else(|| anyhow::anyhow!("task execution not found"))?;
    let candidate = execution
        .candidate_merge_sha
        .as_deref()
        .filter(|sha| !sha.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("execution cannot finish without candidate_merge_sha"))?;
    let integrated = execution
        .integrated_sha
        .as_deref()
        .filter(|sha| !sha.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("execution cannot finish without integrated_sha"))?;
    if candidate != integrated {
        bail!(
            "execution cannot finish: integrated_sha {integrated} differs from candidate_merge_sha {candidate}"
        );
    }

    let run = get_orchestration_run(conn, &execution.orchestration_run_id)?
        .ok_or_else(|| anyhow::anyhow!("orchestration run not found"))?;
    let validation_runs = list_validation_runs(conn, exec_id)?;
    for required in &run.validations {
        let latest = validation_runs
            .iter()
            .filter(|validation| {
                validation.candidate_merge_sha.as_deref() == Some(candidate)
                    && validation.command == required.command
                    && validation.quick_exec_id == required.quick_exec_id
            })
            .max_by_key(|validation| validation.created_at);
        if !latest.is_some_and(crate::models::TaskExecutionValidationRun::passed) {
            bail!(
                "execution cannot finish: validation {:?} has no passing result for candidate {candidate}",
                required.command
            );
        }
    }
    Ok(())
}

/// Attempt a guarded state transition. Returns:
///   • `Err`   — the transition is not permitted by the state machine (a
///     contract violation, including any move out of a terminal state);
///   • `Ok(false)` — the transition is legal but the row moved beneath us
///     (raced CAS, or the row is gone) — the caller should stop;
///   • `Ok(true)`  — the row moved; a journal event was recorded atomically.
pub fn transition_execution(
    conn: &Connection,
    exec_id: &str,
    to: TaskExecutionStatus,
    actor: &OrchestrationActor,
    changes: serde_json::Value,
) -> Result<bool> {
    use TaskExecutionStatus::*;
    let row: Option<(String, Option<String>, Option<String>)> = conn
        .query_row(
            "SELECT status, blocked_from_status, interrupted_from_status \
             FROM task_executions WHERE id = ?1",
            params![exec_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((current, blocked_from_s, interrupted_from_s)) = row else {
        return Ok(false);
    };
    let from = TaskExecutionStatus::from_str(&current)?;

    // Coarse structural gate first (ADR §3).
    if !from.can_transition_to(to) {
        bail!(
            "illegal task-execution transition {} -> {}",
            from.as_str(),
            to.as_str()
        );
    }
    if to == Done {
        assert_execution_can_finish(conn, exec_id)?;
    }
    // `Approved` from a worker-owned state exists only to take back an integration
    // send-back (KT-862). Keep the proof in the shared primitive, like `Done`'s, so
    // no other caller can approve an execution nobody reviewed.
    if to == Approved && matches!(from, Working | Provisioning) {
        let execution = get_task_execution(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("task execution not found"))?;
        if restorable_approval(conn, &execution)?.is_none() {
            bail!(
                "execution cannot return to Approved from {}: it is not an integration \
                 send-back that kept its approved delivery",
                from.as_str()
            );
        }
    }

    // Checkpoint-aware resume guard (ADR §3). A resume out of a Blocked/Interrupted
    // hold must honour the durable origin, not merely the structural matrix — else
    // a Provisioning-origin hold could resume Applying. Cancel/Interrupt/Escalate
    // are the generalized escapes and skip the checkpoint.
    if !matches!(to, Cancelled | Interrupted | Escalated) {
        match from {
            Blocked => {
                let origin = blocked_from_s
                    .as_deref()
                    .and_then(|s| TaskExecutionStatus::from_str(s).ok())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Blocked execution {exec_id} has no blocked_from_status checkpoint"
                        )
                    })?;
                if !TaskExecutionStatus::blocked_resume_allowed(origin, to) {
                    bail!(
                        "illegal Blocked resume {} -> {} (blocked_from = {})",
                        from.as_str(),
                        to.as_str(),
                        origin.as_str()
                    );
                }
            }
            Interrupted => {
                let origin = interrupted_from_s
                    .as_deref()
                    .and_then(|s| TaskExecutionStatus::from_str(s).ok())
                    .ok_or_else(|| {
                        anyhow::anyhow!(
                            "Interrupted execution {exec_id} has no interrupted_from_status checkpoint"
                        )
                    })?;
                if !TaskExecutionStatus::interrupted_resume_allowed(origin, to) {
                    bail!(
                        "illegal Interrupted resume {} -> {} (interrupted_from = {})",
                        from.as_str(),
                        to.as_str(),
                        origin.as_str()
                    );
                }
            }
            _ => {}
        }
    }

    in_savepoint(conn, |conn| {
        let now = Utc::now().to_rfc3339();
        let moved = run_state::claim_status(
            conn,
            RUN_STATE_TABLE,
            exec_id,
            from.as_str(),
            to.as_str(),
            &now,
        )?;
        if !moved {
            return Ok(false);
        }
        if to.is_terminal() {
            conn.execute(
                "UPDATE task_executions SET finished_at = ?2 \
                 WHERE id = ?1 AND finished_at IS NULL",
                params![exec_id, now],
            )?;
            return_cli_worker_to_origin(conn, exec_id, to)?;
            notify_principal_of_terminal(conn, exec_id, to)?;
            if to == TaskExecutionStatus::Failed {
                park_campaign_after_failed_execution(conn, exec_id, actor)?;
            }
        }

        // Maintain the durable resume checkpoints (ADR §3). They only ever reflect
        // a *live* hold: set on entry to Blocked/Interrupted, preserved across an
        // interrupt of a Blocked row (so the deblock still targets `blocked_from`),
        // and cleared once the hold is resumed/advanced out of.
        if to == Blocked {
            // A boot reconcile may decide that an interrupted Provisioning or
            // Applying execution must park. Preserve the ORIGINAL checkpoint,
            // not the synthetic `Interrupted` hop, otherwise the later deblock
            // would have no legal resume target.
            let blocked_origin = if from == Interrupted {
                let interrupted_origin = interrupted_from_s.as_deref().ok_or_else(|| {
                    anyhow::anyhow!(
                        "Interrupted execution {exec_id} has no origin for a Blocked resume"
                    )
                })?;
                if interrupted_origin == Blocked.as_str() {
                    blocked_from_s.as_deref().ok_or_else(|| {
                        anyhow::anyhow!(
                            "Interrupted Blocked execution {exec_id} has no blocked_from_status"
                        )
                    })?
                } else {
                    interrupted_origin
                }
            } else {
                from.as_str()
            };
            if !matches!(blocked_origin, "Provisioning" | "Applying") {
                bail!(
                    "execution {exec_id} cannot enter Blocked from recovery origin {blocked_origin}"
                );
            }
            conn.execute(
                "UPDATE task_executions SET blocked_from_status = ?2 WHERE id = ?1",
                params![exec_id, blocked_origin],
            )?;
        }
        if to == Interrupted {
            conn.execute(
                "UPDATE task_executions SET interrupted_from_status = ?2 WHERE id = ?1",
                params![exec_id, from.as_str()],
            )?;
        }
        // `blocked_reason{,_code}` describe an ACTIVE hold, not its history. Keep
        // them only while the execution is Blocked, or while a Blocked row is
        // temporarily Interrupted and can still resume that exact hold. Every
        // effective resume/advance clears the reason together with the checkpoint
        // in this savepoint. This also makes an unrelated active/terminal
        // transition self-heal a stale pre-KT-426 blocker instead of exposing two
        // contradictory states through task_exec_status. An `Approved` row may
        // also carry a refused-integration hold; leaving Approved clears it here.
        let preserves_blocked_hold = to == Blocked || (from == Blocked && to == Interrupted);
        if !preserves_blocked_hold {
            conn.execute(
                "UPDATE task_executions \
                 SET blocked_from_status = NULL, blocked_reason = NULL, \
                     blocked_reason_code = NULL \
                 WHERE id = ?1",
                params![exec_id],
            )?;
        }
        if from == Interrupted {
            conn.execute(
                "UPDATE task_executions SET interrupted_from_status = NULL WHERE id = ?1",
                params![exec_id],
            )?;
        }

        if to.is_terminal() {
            conn.execute(
                "UPDATE task_execution_recovery SET pending = 0, total_deadline_at = NULL, \
                        activity_deadline_at = NULL, review_deadline_at = NULL, \
                        human_wait_started_at = NULL, updated_at = ?2 \
                 WHERE task_execution_id = ?1",
                params![exec_id, Utc::now().to_rfc3339()],
            )?;
        } else {
            touch_execution_activity(conn, exec_id)?;
        }

        sync_campaign_human_gate(conn, exec_id, from, to, actor)?;

        record_execution_event(
            conn,
            exec_id,
            "transition",
            Some(from),
            Some(to),
            actor,
            changes,
        )?;
        Ok(true)
    })
}

fn park_campaign_after_failed_execution(
    conn: &Connection,
    exec_id: &str,
    actor: &OrchestrationActor,
) -> Result<()> {
    let run_id: String = conn.query_row(
        "SELECT orchestration_run_id FROM task_executions WHERE id = ?1",
        [exec_id],
        |row| row.get(0),
    )?;
    let Some(run) = get_orchestration_run(conn, &run_id)? else {
        return Ok(());
    };
    if run.kind == OrchestrationRunKind::Campaign && !run.control_state.is_terminal() {
        // The terminal card of this execution is a fact and owes nothing
        // (`notify_principal_of_terminal`); the obligation it leaves behind is
        // minted here, by the producer of the park.
        park_campaign_awaiting_human(
            conn,
            &run_id,
            CampaignParkCause::FailedExecution,
            "a child execution failed; decide whether the campaign may continue",
            Some(exec_id),
            actor,
        )?;
    }
    Ok(())
}

/// Why a campaign was parked on a human outside the escalation path. Each cause
/// owes the human something different, so each words its own card.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CampaignParkCause {
    /// A child execution ended `Failed`.
    FailedExecution,
    /// A child execution is waiting on a human decision.
    ChildDecision,
    /// The automatic launch of the next task failed.
    LaunchFailed,
    /// No task is launchable and the plan is not complete.
    PlanBlocked,
}

/// Park a campaign on a human and leave the durable card that says so (KT-650).
///
/// The control-state write propagates its error exactly as before. The card is
/// best effort: it runs in its own savepoint and a failure is logged and
/// swallowed, because losing a card is cheaper than aborting the transition
/// that triggered it — and two of the three callers are not even inside a state
/// transition.
///
/// A card is minted only when the park actually flips the state into
/// `AwaitingHuman`. A campaign that is already parked has a standing card owing
/// a human decision, and a second park adds no new occurrence to settle. (The
/// escalation path publishes its own card in `sync_campaign_human_gate`.)
pub fn park_campaign_awaiting_human(
    conn: &Connection,
    run_id: &str,
    cause: CampaignParkCause,
    reason: &str,
    anchor_exec: Option<&str>,
    actor: &OrchestrationActor,
) -> Result<()> {
    let before = get_orchestration_run(conn, run_id)?.map(|run| run.control_state);
    set_orchestration_control_state(
        conn,
        run_id,
        OrchestrationControlState::AwaitingHuman,
        Some(reason),
        actor,
    )?;
    if before == Some(OrchestrationControlState::AwaitingHuman) {
        return Ok(());
    }
    if let Err(error) = in_savepoint(conn, |conn| {
        publish_campaign_park_card(conn, run_id, cause, reason, anchor_exec)
    }) {
        tracing::warn!(run_id, ?cause, %error, "campaign park card not published");
    }
    Ok(())
}

/// The `HumanActionRequired` card of a campaign parked outside escalation.
///
/// Keyed on the OCCURRENCE (KT-647): the number of times this run entered
/// `AwaitingHuman`, counted from its own journal after the flip was recorded.
/// A run parked, resumed and parked again owns one message and one dedup key per
/// park instead of colliding on the execution. The anchor only names who the
/// card is about; a run-level park (no execution) uses `run`.
fn publish_campaign_park_card(
    conn: &Connection,
    run_id: &str,
    cause: CampaignParkCause,
    reason: &str,
    anchor_exec: Option<&str>,
) -> Result<()> {
    let Some(run) = get_orchestration_run(conn, run_id)? else {
        return Ok(());
    };
    let Some(principal) = crate::db::discussions::get_discussion(conn, &run.discussion_id)? else {
        return Ok(());
    };
    let lang = RoomLang::from_code(&principal.language);

    let task: Option<(i64, String)> = match anchor_exec {
        Some(exec_id) => conn
            .query_row(
                "SELECT t.task_number, t.title FROM task_executions e \
                 JOIN planning_tasks t ON t.id = e.task_id WHERE e.id = ?1",
                [exec_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?,
        None => None,
    };
    let reference = task.as_ref().map(|(number, _)| format!("KT-{number}"));
    let title = match (&reference, &task) {
        (Some(reference), Some((_, title))) => format!("{reference} — {title}"),
        _ => lang
            .pick(
                "Campagne en attente d'une décision humaine",
                "Campaign waiting for a human decision",
                "Campaña a la espera de una decisión humana",
                "活动正在等待人工决定",
            )
            .to_string(),
    };

    let detail: String = reason
        .chars()
        .take(300)
        .map(|c| if c == '`' { '\'' } else { c })
        .collect();
    let (what, action) = match cause {
        CampaignParkCause::FailedExecution => (
            lang.pick(
                "une exécution enfant a échoué",
                "a child execution failed",
                "una ejecución hija falló",
                "一个子执行失败了",
            ),
            lang.pick(
                "Décider si la campagne peut continuer, puis la relancer",
                "Decide whether the campaign may continue, then resume it",
                "Decidir si la campaña puede continuar y luego reanudarla",
                "决定活动能否继续，然后恢复它",
            ),
        ),
        CampaignParkCause::ChildDecision => (
            lang.pick(
                "une exécution enfant attend une décision humaine",
                "a child execution is waiting on a human decision",
                "una ejecución hija espera una decisión humana",
                "一个子执行正在等待人工决定",
            ),
            lang.pick(
                "Trancher la décision de l'exécution enfant, puis relancer la campagne",
                "Settle the child execution's decision, then resume the campaign",
                "Resolver la decisión de la ejecución hija y luego reanudar la campaña",
                "对子执行做出决定，然后恢复活动",
            ),
        ),
        CampaignParkCause::LaunchFailed => (
            lang.pick(
                "le lancement automatique de la tâche suivante a échoué",
                "the automatic launch of the next task failed",
                "el lanzamiento automático de la siguiente tarea falló",
                "下一个任务的自动启动失败了",
            ),
            lang.pick(
                "Corriger la cause de l'échec de lancement, puis relancer la campagne",
                "Fix the cause of the launch failure, then resume the campaign",
                "Corregir la causa del fallo de lanzamiento y luego reanudar la campaña",
                "修复启动失败的原因，然后恢复活动",
            ),
        ),
        CampaignParkCause::PlanBlocked => (
            lang.pick(
                "aucune tâche n'est lançable et le plan n'est pas terminé",
                "no task is launchable and the plan is not complete",
                "ninguna tarea se puede lanzar y el plan no está terminado",
                "没有可启动的任务，且计划尚未完成",
            ),
            lang.pick(
                "Corriger le plan (tâches bloquées ou dépendances), puis relancer la campagne",
                "Correct the plan (blocked tasks or dependencies), then resume the campaign",
                "Corregir el plan (tareas bloqueadas o dependencias) y luego reanudar la campaña",
                "修正计划（受阻的任务或依赖关系），然后恢复活动",
            ),
        ),
    };
    let content = lang.pick(
format!(
            "**{title}**\n\nLa campagne est en pause : {what}. Elle n'enchaînera pas seule.\n\nRaison : `{detail}`"
        ),
format!(
            "**{title}**\n\nThe campaign is paused: {what}. It will not chain on its own.\n\nReason: `{detail}`"
        ),
format!(
            "**{title}**\n\nLa campaña está en pausa: {what}. No encadenará por sí sola.\n\nMotivo: `{detail}`"
        ),
format!(
            "**{title}**\n\n活动已暂停：{what}。它不会自行继续。\n\n原因：`{detail}`"
        ),
);
    let highlight = match &reference {
        Some(reference) => lang.pick(
            format!("{reference} — la campagne attend une décision humaine."),
            format!("{reference} — the campaign is waiting for a human decision."),
            format!("{reference} — la campaña espera una decisión humana."),
            format!("{reference} — 活动正在等待人工决定。"),
        ),
        None => lang
            .pick(
                "La campagne attend une décision humaine.",
                "The campaign is waiting for a human decision.",
                "La campaña espera una decisión humana.",
                "活动正在等待人工决定。",
            )
            .to_string(),
    };

    // Counted AFTER the flip was journalled by `set_orchestration_control_state`,
    // so this park is its own index (>= 1).
    let occurrence: i64 = conn.query_row(
        "SELECT COUNT(*) FROM orchestration_run_events \
         WHERE orchestration_run_id = ?1 AND action = 'control_state_changed' \
           AND to_state = 'awaiting_human'",
        [run_id],
        |row| row.get(0),
    )?;
    let anchor = anchor_exec.unwrap_or("run");
    let message_id = format!("orch-campaign-gate:{run_id}:{anchor}:parked:{occurrence}");
    let already_posted: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
        [&message_id],
        |row| row.get(0),
    )?;
    if already_posted {
        return Ok(());
    }

    let message = DiscussionMessage {
        id: message_id,
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content,
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Orchestration,
    };
    let target = match anchor_exec {
        Some(exec_id) => principal_notice_target(conn, exec_id, principal.agent)?,
        None => MessageTarget::discussion_agent(principal.agent),
    };
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        conn,
        &run.discussion_id,
        &message,
        &[target],
        &[],
        None,
    )?;
    crate::db::discussion_important::publish_steering_card(
        conn,
        &run.discussion_id,
        &message.id,
        crate::db::discussion_important::SteeringCard {
            category: crate::db::discussion_important::ImportantCategory::HumanActionRequired,
            dedup_key: &format!("orch.campaign.gate.{run_id}.{anchor}.parked.{occurrence}"),
            title: &title,
            highlight: &highlight,
            impact: lang.pick(
                "Aucune tâche de cette campagne n'avance tant qu'un humain n'a pas tranché.",
                "No task of this campaign advances until a human decides.",
                "Ninguna tarea de esta campaña avanza hasta que una persona decida.",
                "在有人做出决定之前，此活动的任务都不会推进。",
            ),
            action_required: crate::db::discussion_important::ImportantAction::owed(
                action,
                lang.pick("Humain", "Human", "Persona", "人工"),
            ),
            references: crate::db::discussion_important::ImportantReferences {
                task_ref: reference,
                execution_id: anchor_exec.map(str::to_string),
                ..Default::default()
            },
        },
        &message.timestamp.to_rfc3339(),
    )?;
    Ok(())
}

fn sync_campaign_human_gate(
    conn: &Connection,
    exec_id: &str,
    from: TaskExecutionStatus,
    to: TaskExecutionStatus,
    actor: &OrchestrationActor,
) -> Result<()> {
    if to != TaskExecutionStatus::Escalated && from != TaskExecutionStatus::Escalated {
        return Ok(());
    }
    let run_id: String = conn.query_row(
        "SELECT orchestration_run_id FROM task_executions WHERE id = ?1",
        [exec_id],
        |row| row.get(0),
    )?;
    let Some(run) = get_orchestration_run(conn, &run_id)? else {
        return Ok(());
    };
    if run.kind != OrchestrationRunKind::Campaign {
        return Ok(());
    }
    if to == TaskExecutionStatus::Escalated {
        set_orchestration_control_state(
            conn,
            &run_id,
            OrchestrationControlState::AwaitingHuman,
            Some("an execution escalated beyond the automatic review policy"),
            actor,
        )?;
        // KT-619 — a campaign parked on a human is the steering event that most
        // needs to be findable: nothing advances until somebody decides, and a
        // control-state flip alone leaves no trace anyone reads.
        //
        // This is NOT the terminal card. A terminal says what happened; this one
        // says who now owes what, so it carries a real `action_required` rather
        // than the "nothing is owed" every other steering card carries.
        publish_campaign_gate_card(conn, exec_id, &run_id, CampaignGate::AwaitingHuman)?;
    } else {
        let remaining: i64 = conn.query_row(
            "SELECT COUNT(*) FROM task_executions \
             WHERE orchestration_run_id = ?1 AND status = 'Escalated'",
            [run_id.as_str()],
            |row| row.get(0),
        )?;
        if remaining == 0 && run.control_state == OrchestrationControlState::AwaitingHuman {
            set_orchestration_control_state(
                conn,
                &run_id,
                OrchestrationControlState::Running,
                None,
                actor,
            )?;
            // The wait is over. Without this the room keeps a card saying a
            // human still owes a decision long after they made it — which is
            // worse than no card, because it is read as current.
            publish_campaign_gate_card(conn, exec_id, &run_id, CampaignGate::Resumed)?;
        }
    }
    Ok(())
}

/// Which side of the human gate a campaign just crossed.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CampaignGate {
    AwaitingHuman,
    Resumed,
}

/// Post the campaign's human-gate event in the PARENT room, message and card in
/// the same transaction.
///
/// Keyed on the OCCURRENCE, not on the execution. The first version keyed on
/// `(run, execution, side)` and claimed, in this very comment, a replay safety
/// it did not implement: a second escalation of the same execution re-inserted
/// the same `messages.id`, the UNIQUE constraint fired inside the caller's
/// savepoint, and the whole transition rolled back — so an execution that had
/// been parked on a human once could never be parked again.
///
/// The occurrence is counted from the journal rather than from a status
/// counter. `attempt_no` only advances when the current attempt already carries
/// a review, and `assignment_generation` only advances on a reassignment, while
/// `Escalated -> Approved -> ... -> Working -> Escalated` is a legal loop that
/// touches neither. Transitions INTO `Escalated` are the thing being counted,
/// and `can_transition_to` refuses `Escalated -> Escalated`, so each one is a
/// distinct gate.
fn publish_campaign_gate_card(
    conn: &Connection,
    exec_id: &str,
    run_id: &str,
    gate: CampaignGate,
) -> Result<()> {
    let context: Option<(String, i64, String)> = conn
        .query_row(
            "SELECT e.parent_discussion_id, t.task_number, t.title \
             FROM task_executions e \
             JOIN planning_tasks t ON t.id = e.task_id \
             WHERE e.id = ?1",
            [exec_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((parent, task_number, title)) = context else {
        return Ok(());
    };
    let Some(principal) = crate::db::discussions::get_discussion(conn, &parent)? else {
        return Ok(());
    };
    let reference = format!("KT-{task_number}");
    let lang = RoomLang::from_code(&principal.language);

    let (side, content, category, highlight, impact, action) = match gate {
        CampaignGate::AwaitingHuman => (
            "awaiting",
            lang.pick(
format!(
                    "**Campagne en attente d'une décision humaine — {reference}**\n\nL'exécution `{exec_id}` (**{title}**) a été escaladée : le budget de revue automatique est épuisé. La campagne est en pause et n'enchaînera pas seule."
                ),
format!(
                    "**Campaign waiting for a human decision — {reference}**\n\nExecution `{exec_id}` (**{title}**) was escalated: the automatic review budget is exhausted. The campaign is paused and will not chain on its own."
                ),
format!(
                    "**Campaña a la espera de una decisión humana — {reference}**\n\nLa ejecución `{exec_id}` (**{title}**) fue escalada: el presupuesto de revisión automática se agotó. La campaña está en pausa y no encadenará por sí sola."
                ),
format!(
                    "**活动正在等待人工决定 — {reference}**\n\n执行 `{exec_id}`（**{title}**）已被升级：自动审查预算已用完。活动已暂停，不会自行继续。"
                ),
),
            crate::db::discussion_important::ImportantCategory::HumanActionRequired,
            lang.pick(
format!("{reference} — la campagne attend une décision humaine."),
format!("{reference} — the campaign is waiting for a human decision."),
format!("{reference} — la campaña espera una decisión humana."),
format!("{reference} — 活动正在等待人工决定。"),
),
            lang.pick(
                "Aucune tâche de cette campagne n'avance tant que l'escalade n'est pas tranchée.",
                "No task of this campaign advances until the escalation is settled.", "Ninguna tarea de esta campaña avanza hasta que se resuelva la escalada.", "在升级事项解决之前，此活动的任务都不会推进。",
            )
            .to_string(),
            crate::db::discussion_important::ImportantAction::owed(
                lang.pick(
                    "Trancher l'escalade, puis relancer la campagne",
                    "Settle the escalation, then resume the campaign", "Resolver la escalada y luego reanudar la campaña", "解决升级事项，然后恢复活动",
                ),
                lang.pick("Humain", "Human", "Persona", "人工"),
            ),
        ),
        CampaignGate::Resumed => (
            "resumed",
            lang.pick(
format!(
                    "**Campagne relancée — {reference}**\n\nPlus aucune exécution escaladée : la campagne repasse en `Running` et poursuit avec la prochaine tâche prête."
                ),
format!(
                    "**Campaign resumed — {reference}**\n\nNo escalated execution remains: the campaign goes back to `Running` and continues with the next ready task."
                ),
format!(
                    "**Campaña reanudada — {reference}**\n\nNo queda ninguna ejecución escalada: la campaña vuelve a `Running` y continúa con la siguiente tarea lista."
                ),
format!(
                    "**活动已恢复 — {reference}**\n\n已没有被升级的执行：活动回到 `Running`，并继续下一个就绪的任务。"
                ),
),
            crate::db::discussion_important::ImportantCategory::Decision,
            lang.pick(
format!("{reference} — la campagne repart, l'escalade est levée."),
format!("{reference} — the campaign resumes, the escalation is lifted."),
format!("{reference} — la campaña se reanuda, la escalada se levanta."),
format!("{reference} — 活动已恢复，升级已解除。"),
),
            lang.pick(
                "Les tâches prêtes de la campagne peuvent de nouveau être lancées.",
                "The campaign's ready tasks can be launched again.", "Las tareas listas de la campaña pueden volver a lanzarse.", "活动中就绪的任务可以重新启动。",
            )
            .to_string(),
            crate::db::discussion_important::ImportantAction::none(),
        ),
    };

    // Counted BEFORE `record_execution_event` writes this transition — see the
    // call order in `transition_execution` — so for an opening gate the count
    // is this gate's own index, and for a closing one the escalation it closes
    // is already journalled.
    let escalations: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_execution_events \
         WHERE task_execution_id = ?1 AND to_status = 'Escalated'",
        [exec_id],
        |row| row.get(0),
    )?;
    let occurrence = match gate {
        CampaignGate::AwaitingHuman => escalations,
        CampaignGate::Resumed => escalations.saturating_sub(1),
    };
    let message_id = format!("orch-campaign-gate:{run_id}:{exec_id}:{side}:{occurrence}");

    // Skip the publication rather than raise on a duplicate id. Every query
    // here still returns a `Result`, so this does not make the gate incapable
    // of aborting a transition — it removes the ONE abort this code was
    // creating: a repeated deterministic id hitting `messages.id`. That matters
    // because the principle three functions up, in `publish_steering_card`,
    // says losing a card is cheaper than aborting a terminal transition, and
    // this insert was buying the opposite. Same shape the resume path already
    // uses for its own deterministic id (`api/orchestration.rs`,
    // `orch-resume-worker`).
    let already_posted: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
        [&message_id],
        |row| row.get(0),
    )?;
    if already_posted {
        return Ok(());
    }

    let message = DiscussionMessage {
        id: message_id,
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content,
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Orchestration,
    };
    let targets = [principal_notice_target(conn, exec_id, principal.agent)?];
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        conn,
        &parent,
        &message,
        &targets,
        &[],
        None,
    )?;
    crate::db::discussion_important::publish_steering_card(
        conn,
        &parent,
        &message.id,
        crate::db::discussion_important::SteeringCard {
            category,
            dedup_key: &format!("orch.campaign.gate.{run_id}.{exec_id}.{side}.{occurrence}"),
            title: &format!("{reference} — {title}"),
            highlight: &highlight,
            impact: &impact,
            action_required: action,
            references: crate::db::discussion_important::ImportantReferences {
                task_ref: Some(reference.clone()),
                execution_id: Some(exec_id.to_string()),
                ..Default::default()
            },
        },
        &message.timestamp.to_rfc3339(),
    )?;
    Ok(())
}

/// Record `session_pk` as the CLI steering `exec_id` (KT-790). Only a session of
/// the execution's own parent room can take that role.
pub fn pin_principal_cli_session(
    conn: &Connection,
    exec_id: &str,
    session_pk: i64,
) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE task_executions SET principal_cli_session_id = ?2 \
         WHERE id = ?1 AND principal_cli_session_id IS NOT ?2 \
           AND lead_agent_type IS NULL \
           AND EXISTS (SELECT 1 FROM discussion_sessions s \
                       WHERE s.id = ?2 AND s.disc_id = task_executions.parent_discussion_id \
                         AND s.status <> 'left')",
        params![exec_id, session_pk],
    )?;
    Ok(changed > 0)
}

/// Who a parent-room notice about `exec_id` addresses. A joined CLI is woken only
/// by turns aimed at its exact session, so the pinned principal wins while it is
/// still in that room; otherwise the room's configured agent, as before.
pub fn principal_notice_target(
    conn: &Connection,
    exec_id: &str,
    room_agent: AgentType,
) -> Result<MessageTarget> {
    if let Some(leader) = lead::current(conn, exec_id)? {
        if leader.target.cli_session_id.is_none() {
            return Ok(leader.target);
        }
    }
    let pinned: Option<(i64, String)> = conn
        .query_row(
            "SELECT s.id, s.agent_type FROM task_executions e \
             JOIN discussion_sessions s ON s.id = e.principal_cli_session_id \
             WHERE e.id = ?1 AND s.disc_id = e.parent_discussion_id AND s.status <> 'left'",
            [exec_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(match pinned {
        Some((session_pk, agent)) => MessageTarget::cli(
            crate::db::discussions::parse_agent_type(&agent)?,
            session_pk,
        ),
        None => MessageTarget::discussion_agent(room_agent),
    })
}

/// Keys of the pending decision cards of `discussion_id` whose `task_ref` is
/// `task_ref`. Read in SQL: the card module sits in the layer above this one.
pub fn pending_decision_cards_for_task(
    conn: &Connection,
    discussion_id: &str,
    task_ref: &str,
) -> Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT question_key FROM discussion_questions \
         WHERE discussion_id = ?1 AND state = 'pending' \
           AND json_extract(payload_json, '$.task_ref') = ?2 \
         ORDER BY created_at, id",
    )?;
    let keys = statement
        .query_map(params![discussion_id, task_ref], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(keys)
}

/// Journal action of a review notice held back by a pending decision card.
pub const REVIEW_WAKE_HELD_ACTION: &str = "review_wake_held";

/// Executions of `discussion_id` whose review a card about `task_ref` held, once
/// no pending card holds it. A hold stands until the execution's next
/// transition, so a review that was never held is never listed.
pub fn held_reviews_released_for_task(
    conn: &Connection,
    discussion_id: &str,
    task_ref: &str,
) -> Result<Vec<String>> {
    if !pending_decision_cards_for_task(conn, discussion_id, task_ref)?.is_empty() {
        return Ok(Vec::new());
    }
    Ok(held_reviews(conn, discussion_id)?
        .into_iter()
        .filter(|(_, reference)| reference.as_deref() == Some(task_ref))
        .map(|(exec_id, _)| exec_id)
        .collect())
}

/// Held reviews of `discussion_id` that no pending card holds any more, whatever
/// removed the card (its message was deleted by an edit, for one).
pub fn held_reviews_released_in_room(
    conn: &Connection,
    discussion_id: &str,
) -> Result<Vec<String>> {
    let mut released = Vec::new();
    for (exec_id, reference) in held_reviews(conn, discussion_id)? {
        let still_held = match reference {
            Some(reference) => {
                !pending_decision_cards_for_task(conn, discussion_id, &reference)?.is_empty()
            }
            None => false,
        };
        if !still_held {
            released.push(exec_id);
        }
    }
    Ok(released)
}

/// Executions of the room awaiting review that carry a held-review mark since
/// their latest transition, with their task reference.
/// KT-2022 — whether the answer to a card that held `exec_id`'s review (since its
/// last transition) queued a turn for the agent that asked it, still to run or
/// running: that turn reads the answer and continues, so the release adds no
/// notice and no turn over it.
pub fn held_card_answer_turn_active(
    conn: &Connection,
    exec_id: &str,
    discussion_id: &str,
) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_execution_events h \
         JOIN json_each(h.changes_json, '$.cards') card \
         JOIN discussion_questions q \
           ON q.discussion_id = ?2 AND q.question_key = card.value \
         JOIN agent_dispatch_jobs j \
           ON j.discussion_id = ?2 AND j.status IN ('Pending', 'Running') \
          AND j.trigger_message_id IN ('question-answer:' || q.id, \
                                       'question-decline:' || q.id, \
                                       'question-relay:' || q.id) \
         WHERE h.task_execution_id = ?1 AND h.action = ?3 \
           AND h.rowid > COALESCE((SELECT MAX(t.rowid) FROM task_execution_events t \
                                    WHERE t.task_execution_id = ?1 \
                                      AND t.to_status IS NOT NULL), 0))",
        params![exec_id, discussion_id, REVIEW_WAKE_HELD_ACTION],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

fn held_reviews(conn: &Connection, discussion_id: &str) -> Result<Vec<(String, Option<String>)>> {
    let held: Vec<(String, String)> = {
        let mut statement = conn.prepare(
            "SELECT e.id, e.task_id FROM task_executions e \
             WHERE e.parent_discussion_id = ?1 AND e.status = ?2 \
               AND EXISTS (SELECT 1 FROM task_execution_events h \
                           WHERE h.task_execution_id = e.id AND h.action = ?3 \
                             AND h.rowid > COALESCE((SELECT MAX(t.rowid) \
                                                       FROM task_execution_events t \
                                                      WHERE t.task_execution_id = e.id \
                                                        AND t.to_status IS NOT NULL), 0)) \
             ORDER BY e.created_at, e.id",
        )?;
        let rows = statement
            .query_map(
                params![
                    discussion_id,
                    TaskExecutionStatus::AwaitingReview.as_str(),
                    REVIEW_WAKE_HELD_ACTION
                ],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    let mut out = Vec::new();
    for (exec_id, task_id) in held {
        // Same reference the wake compares the card's `task_ref` with.
        let reference =
            crate::db::planning::get_task(conn, &task_id)?.map(|task| task.summary.reference);
        out.push((exec_id, reference));
    }
    Ok(out)
}

/// Every terminal child event leaves a bounded, deterministic obligation in the
/// principal room. It carries a typed target but zero native dispatch: joined
/// principals wake via `wait_for_peer`; nothing waits on a native turn here, as a
/// campaign launches its next task and parks on a failure by itself (KT-2507).
fn notify_principal_of_terminal(
    conn: &Connection,
    exec_id: &str,
    terminal: TaskExecutionStatus,
) -> Result<()> {
    let context: Option<(String, Option<String>, i64, String)> = conn
        .query_row(
            "SELECT e.parent_discussion_id, e.sub_discussion_id, t.task_number, t.title \
             FROM task_executions e \
             JOIN planning_tasks t ON t.id = e.task_id \
             WHERE e.id = ?1",
            [exec_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((parent, child, task_number, title)) = context else {
        return Ok(());
    };
    let reference = format!("KT-{task_number}");
    let Some(principal) = crate::db::discussions::get_discussion(conn, &parent)? else {
        return Ok(());
    };
    let lang = RoomLang::from_code(&principal.language);
    let status = terminal.as_str();
    let content = lang.pick(
        {
            let child_link = child
                .as_deref()
                .map(|id| format!(" Sous-discussion : `{id}`."))
                .unwrap_or_default();
            format!(
                "**Événement d'orchestration — {reference}**\n\n\
                 L'exécution `{exec_id}` (**{title}**) est maintenant `{status}`.{child_link} \
                 Relisez l'état de la campagne et poursuivez avec la prochaine tâche prête ; \
                 n'enchaînez pas si une décision humaine est signalée."
            )
        },
        {
            let child_link = child
                .as_deref()
                .map(|id| format!(" Sub-discussion: `{id}`."))
                .unwrap_or_default();
            format!(
                "**Orchestration event — {reference}**\n\n\
                 Execution `{exec_id}` (**{title}**) is now `{status}`.{child_link} \
                 Re-read the campaign state and continue with the next ready task; \
                 do not chain if a human decision is flagged."
            )
        },
        {
            let child_link = child
                .as_deref()
                .map(|id| format!(" Subdiscusión: `{id}`."))
                .unwrap_or_default();
            format!(
                "**Evento de orquestación — {reference}**\n\n\
                 La ejecución `{exec_id}` (**{title}**) ahora está en `{status}`.{child_link} \
                 Vuelve a leer el estado de la campaña y continúa con la siguiente tarea lista; \
                 no encadenes si se señala una decisión humana."
            )
        },
        {
            let child_link = child
                .as_deref()
                .map(|id| format!(" 子讨论：`{id}`。"))
                .unwrap_or_default();
            format!(
                "**编排事件 — {reference}**\n\n\
                 执行 `{exec_id}`（**{title}**）现在处于 `{status}`。{child_link}\
                 请重新读取活动状态并继续下一个就绪的任务；如果标记了人工决定，请不要继续推进。"
            )
        },
    );
    let message = DiscussionMessage {
        id: format!("orch-principal-terminal:{exec_id}:{}", terminal.as_str()),
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content,
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Orchestration,
    };
    let targets = [principal_notice_target(conn, exec_id, principal.agent)?];
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        conn,
        &parent,
        &message,
        &targets,
        &[],
        None,
    )?;

    // Routine accepted deliveries stay ordinary notifications. A human or
    // orchestrator may explicitly publish a separate accepted_delivery card
    // when the fact merits it; Done alone is not that editorial decision.
    if terminal == TaskExecutionStatus::Done {
        return Ok(());
    }
    // Failed/cancelled execution is a blocking steering event. Its card and
    // source notification remain in the same transaction.
    let highlight = lang.pick(
        format!("{reference} — exécution terminée en `{status}`."),
        format!("{reference} — execution ended as `{status}`."),
        format!("{reference} — ejecución terminada en `{status}`."),
        format!("{reference} — 执行以 `{status}` 结束。"),
    );
    crate::db::discussion_important::publish_steering_card(
        conn,
        &parent,
        &message.id,
        crate::db::discussion_important::SteeringCard {
            category: crate::db::discussion_important::ImportantCategory::BlockingAlert,
            dedup_key: &format!("orch.terminal.{exec_id}.{}", terminal.as_str()),
            title: &format!("{reference} — {title}"),
            highlight: &highlight,
            impact: lang.pick(
                "La tâche n'a pas abouti ; la suite de la campagne dépend d'une décision.",
                "The task did not succeed; the rest of the campaign depends on a decision.",
                "La tarea no tuvo éxito; la continuación de la campaña depende de una decisión.",
                "该任务未成功；活动的后续取决于一项决定。",
            ),
            // A terminal transition is a fact, not an obligation. What follows
            // it may be one, and that card is minted by whatever produces it.
            action_required: crate::db::discussion_important::ImportantAction::none(),
            references: crate::db::discussion_important::ImportantReferences {
                task_ref: Some(reference.clone()),
                execution_id: Some(exec_id.to_string()),
                ..Default::default()
            },
        },
        &message.timestamp.to_rfc3339(),
    )?;
    Ok(())
}

/// Compatibility return for CLI workers accepted by older bridges, which physically
/// moved the session into the child. New execution-scoped grants already leave the
/// session in its origin; in that case this is a validated no-op and emits no false
/// "returned" trace. Native agents have no movable source binding.
fn return_cli_worker_to_origin(
    conn: &Connection,
    exec_id: &str,
    terminal: TaskExecutionStatus,
) -> Result<()> {
    let context: Option<TerminalWorkerContext> = conn
        .query_row(
            "SELECT parent_discussion_id, sub_discussion_id, worker_target_kind, \
                    worker_cli_session_id, worker_agent_type \
               FROM task_executions WHERE id = ?1",
            [exec_id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let Some((origin, Some(child), Some(kind), Some(session_pk), worker_agent)) = context else {
        return Ok(());
    };
    if kind != "cli" || origin == child {
        return Ok(());
    }

    let moved = crate::db::cli_worker_bindings::return_to_origin(
        conn,
        exec_id,
        session_pk,
        worker_agent.as_deref(),
        &origin,
        &child,
    )?;
    if !moved {
        return Ok(());
    }

    let worker = worker_agent.unwrap_or_else(|| "CLI worker".to_string());
    let terminal = terminal.as_str();
    let timestamp = Utc::now();
    let message = |id: String, content: String| DiscussionMessage {
        id,
        role: MessageRole::System,
        channel: MessageChannel::Main,
        content,
        agent_type: None,
        timestamp,
        tokens_used: 0,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: None,
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        session_tokens_at_message: None,
        recovered_partial: false,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Orchestration,
    };
    let child_message = message(
        format!("orch-return-child:{exec_id}:{terminal}"),
        format!(
            "↩ Worker `{worker}` returned to the origin discussion `{origin}` after execution `{exec_id}` reached `{terminal}`."
        ),
    );
    let origin_message = message(
        format!("orch-return-origin:{exec_id}:{terminal}"),
        format!(
            "↩ Worker `{worker}` returned from child discussion `{child}` after execution `{exec_id}` reached `{terminal}`."
        ),
    );
    crate::db::discussions::insert_message(conn, &child, &child_message)?;
    crate::db::discussions::insert_message(conn, &origin, &origin_message)?;
    Ok(())
}

/// One step of the integration saga (ADR §4bis). Each variant names the columns it
/// pins together with the transition it commits, because the two must land in the
/// same transaction: `saga_resume_action` reads the columns back at boot and infers
/// what happened from the pair. A status that disagrees with its checkpoints is not
/// a stale row, it is an unreadable one.
#[derive(Debug, Clone, Copy)]
pub enum IntegrationStep<'a> {
    /// Approved → Integrating. Pins the parent tip the candidate is built on; this
    /// sha is the CAS anchor every later step compares the real ref against.
    CandidateAnchored { target_sha: &'a str },
    /// Stays in Integrating. Records the candidate once it exists — the reader tells
    /// "not built yet" from "built" by this column alone, so it earns its own step.
    CandidateBuilt { merge_sha: &'a str },
    /// Integrating → Validating.
    ValidationsStarted,
    /// Validating → Applying. Pins the backup ref, written before the parent moves:
    /// after this point the parent can change, and the ref is how it comes back.
    ApplyArmed { backup_ref: &'a str },
    /// Applying → Done. Records what the parent actually became, and completes
    /// the plan task: the delivery reached the default branch.
    Integrated { integrated_sha: &'a str },
    /// Applying → Done, like [`Self::Integrated`], but the target is a campaign or
    /// feature branch (KT-1519): the execution is done, the plan task is not — it
    /// stays open, integrated and awaiting the merge into the default branch.
    IntegratedAwaitingMerge {
        integrated_sha: &'a str,
        branch: &'a str,
    },
}

impl IntegrationStep<'_> {
    /// The status this step departs from. A step attempted from anywhere else is a
    /// replay or a race, never a write.
    fn expects(&self) -> TaskExecutionStatus {
        use TaskExecutionStatus::*;
        match self {
            Self::CandidateAnchored { .. } => Approved,
            Self::CandidateBuilt { .. } => Integrating,
            Self::ValidationsStarted => Integrating,
            Self::ApplyArmed { .. } => Validating,
            Self::Integrated { .. } | Self::IntegratedAwaitingMerge { .. } => Applying,
        }
    }

    /// The status this step commits, or `None` when it only pins a column.
    fn advances_to(&self) -> Option<TaskExecutionStatus> {
        use TaskExecutionStatus::*;
        match self {
            Self::CandidateAnchored { .. } => Some(Integrating),
            Self::CandidateBuilt { .. } => None,
            Self::ValidationsStarted => Some(Validating),
            Self::ApplyArmed { .. } => Some(Applying),
            Self::Integrated { .. } | Self::IntegratedAwaitingMerge { .. } => Some(Done),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum IntegrationCheckpointOutcome {
    /// The columns and the transition landed together; `status` is where the
    /// execution now stands.
    Committed { status: TaskExecutionStatus },
    /// The execution is not in the status this step departs from. A replay of an
    /// already-committed step lands here instead of writing a second time — the
    /// status gate IS the idempotency guard, as everywhere else in this module.
    NotInStep { status: TaskExecutionStatus },
    /// The execution was ready to finish but its plan task was no longer
    /// `InProgress`. The whole checkpoint (including integrated_sha) rolled
    /// back so the two durable aggregates cannot disagree.
    TaskNotCompletable,
    /// The execution vanished beneath the checkpoint.
    ExecutionRaced,
}

/// The DoD items the approved attempt verified as met, with the evidence each
/// one carries. A principal's `dod_verifications` entry wins; an item it does not
/// name falls back to the delivery manifest's own `met` claim (a human approve
/// supplies no principal evidence). Unreadable stored JSON yields nothing: the
/// unticked-item guard then refuses the completion instead of guessing.
fn approved_dod_evidence(conn: &Connection, exec_id: &str) -> Result<Vec<(String, String)>> {
    let Some(attempt_no) = approved_attempt(conn, exec_id)? else {
        return Ok(Vec::new());
    };
    let mut evidence: Vec<(String, String)> = Vec::new();
    if let Some(delivery) = crate::db::worker_deliveries::get_delivery(conn, exec_id, attempt_no)? {
        if let Ok(manifest) =
            serde_json::from_str::<crate::models::DeliveryManifestV1>(&delivery.manifest_json)
        {
            for status in manifest.dod_status.into_iter().filter(|status| status.met) {
                let text = status.evidence.unwrap_or_default();
                if !text.trim().is_empty() {
                    evidence.push((status.dod_id, text));
                }
            }
        }
    }
    if let Some(review) = crate::db::worker_reviews::get_review(conn, exec_id, attempt_no)? {
        if let Ok(decision) =
            serde_json::from_str::<crate::models::ReviewDecisionV1>(&review.decision_json)
        {
            if decision.decision == crate::models::ReviewVerdict::Approve {
                for verification in decision.dod_verifications.into_iter().filter(|v| v.met) {
                    evidence.retain(|(id, _)| *id != verification.dod_id);
                    evidence.push((verification.dod_id, verification.evidence));
                }
            }
        }
    }
    Ok(evidence)
}

/// The attempt the integration carries: the current one, or after a send-back taken back
/// (KT-862), the latest delivered attempt when its review is an approve (KT-2239).
pub fn approved_attempt(conn: &Connection, exec_id: &str) -> Result<Option<u32>> {
    let Some(current) = conn
        .query_row(
            "SELECT attempt_no FROM task_executions WHERE id = ?1",
            params![exec_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(None);
    };
    let current = current as u32;
    if crate::db::worker_deliveries::get_delivery(conn, exec_id, current)?.is_some() {
        return Ok(Some(current));
    }
    let Some(delivered) = crate::db::worker_deliveries::list_deliveries(conn, exec_id)?
        .into_iter()
        .map(|delivery| delivery.attempt_no)
        .filter(|attempt| *attempt < current)
        .max()
    else {
        return Ok(Some(current));
    };
    let approved = crate::db::worker_reviews::get_review(conn, exec_id, delivered)?
        .is_some_and(|review| review.decision == "approve");
    Ok(Some(if approved { delivered } else { current }))
}

/// KT-1262 — the worker DoD items the Integrated checkpoint would leave
/// unticked: unticked now and not verified by the approved attempt. A
/// post-integration live check is not one. Read BEFORE the git apply, so an item
/// added between approve and integration holds the approval while the target is
/// untouched, instead of parking an execution whose code already landed.
pub fn unverified_worker_dod(conn: &Connection, exec_id: &str) -> Result<Vec<(String, String)>> {
    let Some(task_id) = conn
        .query_row(
            "SELECT task_id FROM task_executions WHERE id = ?1",
            params![exec_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?
    else {
        return Ok(Vec::new());
    };
    let verified = approved_dod_evidence(conn, exec_id)?
        .into_iter()
        .filter(|(_, evidence)| !evidence.trim().is_empty())
        .map(|(dod_id, _)| dod_id)
        .collect::<std::collections::HashSet<_>>();
    Ok(
        crate::db::planning::unticked_worker_dod_within_tx(conn, &task_id)?
            .into_iter()
            .filter(|(dod_id, _)| !verified.contains(dod_id))
            .collect(),
    )
}

/// KT-1515 — `(reference, status)` of the task of `exec_id` when it is no longer
/// `in_progress`: the Integrated checkpoint completes only a task in progress.
fn task_left_in_progress(conn: &Connection, exec_id: &str) -> Result<Option<(String, String)>> {
    Ok(conn
        .query_row(
            "SELECT t.task_number, t.status FROM task_executions e
               JOIN planning_tasks t ON t.id = e.task_id
              WHERE e.id = ?1",
            params![exec_id],
            |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?
        .filter(|(_, status)| status != "in_progress")
        .map(|(number, status)| (format!("KT-{number}"), status)))
}

/// KT-1515 — why the Integrated checkpoint would not complete the task of
/// `exec_id`, as `(cause, fix)`; `None` when it would. Read from durable state
/// only, so it holds before the target moves what the checkpoint refuses after.
pub fn task_completion_refusal(
    conn: &Connection,
    exec_id: &str,
) -> Result<Option<(String, String)>> {
    if let Some((reference, status)) = task_left_in_progress(conn, exec_id)? {
        return Ok(Some((
            format!(
                "task {reference} is `{status}`, not `in_progress`: its status was changed \
                 while this execution held it, and an integration completes only a task in \
                 progress"
            ),
            format!("Remettez {reference} en `in_progress` (`task_update`)."),
        )));
    }
    let unverified = unverified_worker_dod(conn, exec_id)?;
    if unverified.is_empty() {
        return Ok(None);
    }
    let listed = unverified
        .iter()
        .map(|(dod_id, sentence)| format!("`{dod_id}` ({sentence})"))
        .collect::<Vec<_>>()
        .join(", ");
    Ok(Some((
        format!("the DoD has item(s) the approve did not verify: {listed}"),
        "Cochez chaque item avec sa preuve (`task_update_dod`).".to_string(),
    )))
}

/// Commit one integration-saga step: pin its checkpoint columns and its transition
/// in a single transaction (ADR §4bis, KT-320 DoD-7). The four columns declared by
/// migration 127 come alive here — until this, the boot-time reconciliation reasoned
/// over columns nobody ever wrote, so every resume decision was taken on NULLs.
pub fn commit_integration_checkpoint(
    conn: &Connection,
    exec_id: &str,
    step: IntegrationStep<'_>,
    actor: &OrchestrationActor,
) -> Result<IntegrationCheckpointOutcome> {
    let tx = conn.unchecked_transaction()?;
    let current: Option<String> = tx
        .query_row(
            "SELECT status FROM task_executions WHERE id = ?1",
            params![exec_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(current) = current else {
        return Ok(IntegrationCheckpointOutcome::ExecutionRaced);
    };
    let status = TaskExecutionStatus::from_str(&current)?;
    if status != step.expects() {
        return Ok(IntegrationCheckpointOutcome::NotInStep { status });
    }

    // Pin the columns FIRST: a crash between the write and the transition leaves a
    // checkpoint ahead of its status, which the reader treats as "not there yet" and
    // simply redoes. The reverse order would leave a status claiming work whose
    // anchor was never recorded — the one shape `saga_resume_action` cannot recover.
    let now = Utc::now().to_rfc3339();
    match step {
        IntegrationStep::CandidateAnchored { target_sha } => {
            tx.execute(
                "UPDATE task_executions
                    SET candidate_target_sha = ?2, candidate_merge_sha = NULL,
                        integrated_sha = NULL, updated_at = ?3
                  WHERE id = ?1",
                params![exec_id, target_sha, now],
            )?;
        }
        IntegrationStep::CandidateBuilt { merge_sha } => {
            tx.execute(
                "UPDATE task_executions SET candidate_merge_sha = ?2, updated_at = ?3 WHERE id = ?1",
                params![exec_id, merge_sha, now],
            )?;
        }
        IntegrationStep::ValidationsStarted => {}
        IntegrationStep::ApplyArmed { backup_ref } => {
            tx.execute(
                "UPDATE task_executions SET backup_ref = ?2, updated_at = ?3 WHERE id = ?1",
                params![exec_id, backup_ref, now],
            )?;
        }
        IntegrationStep::Integrated { integrated_sha }
        | IntegrationStep::IntegratedAwaitingMerge { integrated_sha, .. } => {
            tx.execute(
                "UPDATE task_executions SET integrated_sha = ?2, updated_at = ?3 WHERE id = ?1",
                params![exec_id, integrated_sha, now],
            )?;
            let task_id: String = tx.query_row(
                "SELECT task_id FROM task_executions WHERE id = ?1",
                [exec_id],
                |row| row.get(0),
            )?;
            // KT-1262 — the approve's evidence reaches the DoD before the task
            // completes; `mark_task_done_within_tx` then refuses a task that
            // still has an unticked worker item (the transaction rolls back).
            let verified = approved_dod_evidence(&tx, exec_id)?;
            crate::db::planning::tick_verified_dod_within_tx(&tx, &task_id, &verified, actor)?;
            let completed = match step {
                IntegrationStep::IntegratedAwaitingMerge { branch, .. } => {
                    crate::db::planning::mark_task_awaiting_merge_within_tx(
                        &tx,
                        &task_id,
                        branch,
                        integrated_sha,
                        actor,
                    )?
                }
                _ => crate::db::planning::mark_task_done_within_tx(&tx, &task_id, actor)?,
            };
            if !completed {
                return Ok(IntegrationCheckpointOutcome::TaskNotCompletable);
            }
        }
    }

    let landed = match step.advances_to() {
        Some(to) => {
            if !transition_execution(&tx, exec_id, to, actor, serde_json::json!({}))? {
                return Ok(IntegrationCheckpointOutcome::ExecutionRaced);
            }
            to
        }
        None => {
            // A column-only step still deserves a journal line: without it the
            // candidate appears in the row with nothing saying when it was built.
            record_execution_event(
                &tx,
                exec_id,
                "integration_checkpoint",
                Some(status),
                Some(status),
                actor,
                serde_json::json!({}),
            )?;
            status
        }
    };
    tx.commit()?;
    Ok(IntegrationCheckpointOutcome::Committed { status: landed })
}

// ─── Events ──────────────────────────────────────────────────────────────────

/// Journal one transition/event with an attributed actor. Autonomous transitions
/// use `PlanningActorKind::Backend`/`System`; a worker/principal action uses
/// `Agent` (or `Human`), matching the non-spoofable identities planning uses.
pub fn record_execution_event(
    conn: &Connection,
    exec_id: &str,
    action: &str,
    from: Option<TaskExecutionStatus>,
    to: Option<TaskExecutionStatus>,
    actor: &OrchestrationActor,
    changes: serde_json::Value,
) -> Result<()> {
    conn.execute(
        "INSERT INTO task_execution_events \
         (id, task_execution_id, action, from_status, to_status, actor_kind, actor_id, \
          actor_session_id, changes_json, source_message_id, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            Uuid::new_v4().to_string(),
            exec_id,
            action,
            from.map(|s| s.as_str()),
            to.map(|s| s.as_str()),
            actor.kind.as_str(),
            actor.id,
            actor.session_id,
            serde_json::to_string(&changes)?,
            actor.source_message_id,
            Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn list_execution_events(conn: &Connection, exec_id: &str) -> Result<Vec<TaskExecutionEvent>> {
    let mut stmt = conn.prepare(
        "SELECT id, task_execution_id, action, from_status, to_status, actor_kind, \
                actor_id, actor_session_id, changes_json, source_message_id, created_at \
         FROM task_execution_events WHERE task_execution_id = ?1 \
         ORDER BY created_at ASC, rowid ASC",
    )?;
    let events = stmt
        .query_map(params![exec_id], row_to_event)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(events)
}

const DELIVERY_REFUSED_ACTION: &str = "delivery_refused";
const DOD_READOPTED_ACTION: &str = "dod_readopted";

/// KT-1402 — journal why a `task_exec_deliver` was refused. The worker sees the
/// refusal as a tool error; without this row the principal only learns that the
/// worker ended without delivering.
pub fn record_delivery_refusal(
    conn: &Connection,
    exec_id: &str,
    attempt_no: u32,
    detail: &str,
    actor: &OrchestrationActor,
) -> Result<()> {
    record_execution_event(
        conn,
        exec_id,
        DELIVERY_REFUSED_ACTION,
        None,
        None,
        actor,
        serde_json::json!({ "detail": detail, "attempt": attempt_no }),
    )
}

/// The latest delivery refusal still in force: a later transition into
/// `Working`, a reassignment or a DoD re-adoption starts a fresh turn against
/// fresh facts, and an accepted delivery (the move to `AwaitingReview`)
/// supersedes a refusal from the same turn. The refusal event itself stays in
/// the journal as history.
pub fn latest_delivery_refusal(conn: &Connection, exec_id: &str) -> Result<Option<String>> {
    let latest: Option<String> = conn
        .query_row(
            "SELECT changes_json FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 \
               AND rowid > COALESCE((SELECT MAX(rowid) FROM task_execution_events \
                                      WHERE task_execution_id = ?1 \
                                        AND (to_status IN ('Working', 'AwaitingReview') \
                                             OR action IN (?3, 'worker_reassigned'))), 0) \
             ORDER BY rowid DESC LIMIT 1",
            params![exec_id, DELIVERY_REFUSED_ACTION, DOD_READOPTED_ACTION],
            |row| row.get(0),
        )
        .optional()?;
    latest
        .map(|changes| {
            let changes: serde_json::Value = serde_json::from_str(&changes)?;
            Ok(changes["detail"].as_str().map(str::to_string))
        })
        .transpose()
        .map(Option::flatten)
}

/// Does this execution still owe the worker a delivery judged against the
/// task's DoD? Once a delivery awaits review the launch-time snapshot is the
/// reference instead (KT-1291), so those states keep theirs.
fn awaits_a_delivery(execution: &TaskExecution) -> bool {
    use TaskExecutionStatus::*;
    let owes = |status: Option<TaskExecutionStatus>| {
        matches!(
            status,
            Some(Pending | Provisioning | Working | ChangesRequested)
        )
    };
    match execution.status {
        Blocked => owes(execution.blocked_from_status),
        status => owes(Some(status)),
    }
}

/// Do two DoD versions ask the worker for something different? Ticks and
/// evidence are progress, not requirements, so they are ignored; a reworded
/// sentence or another verification kind is a change even under the same id.
pub(crate) fn dod_requirements_differ(
    before: &[crate::models::PlanningDodItem],
    after: &[crate::models::PlanningDodItem],
) -> bool {
    let key = |items: &[crate::models::PlanningDodItem]| {
        items
            .iter()
            .map(|item| (item.id.clone(), item.sentence.clone(), item.verification))
            .collect::<Vec<_>>()
    };
    key(before) != key(after)
}

/// KT-1402 — point an execution's DoD snapshot at the task's current DoD.
/// `requirements_changed` covers an edit that keeps every id (a reworded
/// sentence): the snapshot is then unchanged but the worker must still be told.
/// Returns whether anything changed.
pub(crate) fn readopt_dod_snapshot(
    conn: &Connection,
    exec_id: &str,
    dod_ids: &[String],
    requirements_changed: bool,
    cause: &str,
    actor: &OrchestrationActor,
) -> Result<bool> {
    in_savepoint(conn, |conn| {
        let Some(execution) = get_task_execution(conn, exec_id)? else {
            return Ok(false);
        };
        // No snapshot = a pre-snapshot execution: delivery already tells it to
        // relaunch, and there is no earlier DoD to announce a change from.
        match execution.worker_dod_ids.as_deref() {
            Some(snapshot) if requirements_changed || snapshot != dod_ids => {}
            _ => return Ok(false),
        }
        conn.execute(
            "UPDATE task_executions SET worker_dod_ids_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![
                exec_id,
                serde_json::to_string(dod_ids)?,
                Utc::now().to_rfc3339()
            ],
        )?;
        record_execution_event(
            conn,
            exec_id,
            DOD_READOPTED_ACTION,
            None,
            None,
            actor,
            serde_json::json!({
                "cause": cause,
                "previous": execution.worker_dod_ids,
                "current": dod_ids,
            }),
        )?;
        Ok(true)
    })
}

/// KT-1402 — the task's DoD was edited: every execution of the task that still
/// owes a delivery adopts the new one and its worker is told in its own
/// discussion. Without that, the worker's delivery is refused for a drift it
/// cannot see and the whole turn is lost. `before` is the DoD as it stood
/// before the edit, so a reworded sentence under an unchanged id is noticed too.
/// Returns the adopting execution ids.
pub(crate) fn adopt_task_dod_into_live_executions(
    conn: &Connection,
    task_id: &str,
    before: &[crate::models::PlanningDodItem],
    actor: &OrchestrationActor,
) -> Result<Vec<String>> {
    let Some(task) = crate::db::planning::get_task(conn, task_id)? else {
        return Ok(Vec::new());
    };
    let requirements_changed = dod_requirements_differ(before, &task.definition_of_done);
    let dod_ids = task
        .definition_of_done
        .iter()
        .map(|item| item.id.clone())
        .collect::<Vec<_>>();
    let candidates = conn
        .prepare("SELECT id FROM task_executions WHERE task_id = ?1")?
        .query_map(params![task_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut adopted = Vec::new();
    for exec_id in candidates {
        let Some(execution) = get_task_execution(conn, &exec_id)? else {
            continue;
        };
        if !awaits_a_delivery(&execution) {
            continue;
        }
        if !readopt_dod_snapshot(
            conn,
            &exec_id,
            &dod_ids,
            requirements_changed,
            "task_dod_edited",
            actor,
        )? {
            continue;
        }
        if let Some(child) = execution.sub_discussion_id.as_deref() {
            let lang = crate::db::discussions::room_lang(conn, &execution.parent_discussion_id);
            let message = crate::core::orchestration_messages::orchestrator_message(
                format!("orch-dod-readopted:{exec_id}:{}", Uuid::new_v4()),
                dod_readopted_notice(lang, &task.definition_of_done),
            );
            crate::db::discussions::insert_message(conn, child, &message)?;
        }
        adopted.push(exec_id);
    }
    Ok(adopted)
}

/// KT-2125 — for each live (non-terminal) execution of a task, whether it works to
/// the task's current Definition of Done, read from durable state. A DoD edit
/// answers with this, so the principal knows which execution adopted it and which
/// did not (and why). Ids are launch-time snapshots, compared in order.
pub fn dod_adoption_report(conn: &Connection, task_ref: &str) -> Result<Vec<serde_json::Value>> {
    let Some(task) = crate::db::planning::get_task(conn, task_ref)? else {
        return Ok(Vec::new());
    };
    let current = task
        .definition_of_done
        .iter()
        .map(|item| item.id.clone())
        .collect::<Vec<_>>();
    let execution_ids = conn
        .prepare("SELECT id FROM task_executions WHERE task_id = ?1")?
        .query_map(params![task.summary.id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut report = Vec::new();
    for exec_id in execution_ids {
        let Some(execution) = get_task_execution(conn, &exec_id)? else {
            continue;
        };
        if execution.status.is_terminal() {
            continue;
        }
        let adopted = execution.worker_dod_ids.as_deref() == Some(current.as_slice());
        let note = dod_adoption_note(&execution, adopted);
        report.push(serde_json::json!({
            "execution_id": exec_id,
            "status": execution.status,
            "adopted": adopted,
            "note": note,
        }));
    }
    Ok(report)
}

/// KT-2125 — the action a principal takes for one live execution, read from the
/// status it is in. A `Blocked` hold reads as the status it was taken from, as
/// `awaits_a_delivery` does. Each branch names only what the code does: a
/// `request_changes` adopts (checkpoint), a `task_exec_reassign` adopts
/// (`reassign_execution_worker_keeping_origin`), a `task_exec_resume` does not.
fn dod_adoption_note(execution: &TaskExecution, adopted: bool) -> String {
    use TaskExecutionStatus::*;
    if adopted {
        return "adopted: this execution works to the current Definition of Done".to_string();
    }
    if execution.worker_dod_ids.is_none() {
        return "not adopted: no launch-time snapshot; cancel it and launch a fresh execution"
            .to_string();
    }
    let status = match execution.status {
        Blocked => execution.blocked_from_status,
        status => Some(status),
    };
    match status {
        Some(AwaitingReview) => "not adopted yet: the delivery under review keeps its launch-time \
            Definition of Done. request_changes adopts the current one and lists its items in the \
            rework brief. Approve checks the current items: each needs a principal \
            dod_verifications entry, and a missing or unmet one blocks approve"
            .to_string(),
        Some(Interrupted) => match execution.interrupted_from_status {
            Some(Working | ChangesRequested) => "not adopted: this execution is interrupted; \
                task_exec_reassign adopts the current Definition of Done (task_exec_resume keeps \
                the launch-time one)"
                .to_string(),
            _ => "not adopted: this execution is interrupted from a status that cannot be \
                reassigned; cancel it and launch a fresh execution, which adopts the current \
                Definition of Done"
                .to_string(),
        },
        Some(Working | ChangesRequested) => "not adopted: this execution still owes its delivery \
            against the launch-time Definition of Done; task_exec_reassign adopts the current one"
            .to_string(),
        Some(Escalated) => "not adopted: this execution is escalated; task_exec_reassign adopts \
            the current Definition of Done, unless its recovery action refuses the reassignment"
            .to_string(),
        Some(Pending | Provisioning) => "not adopted: this execution has not started its worker \
            yet; cancel it and launch a fresh execution, which adopts the current Definition of Done"
            .to_string(),
        Some(
            status @ (Approved | Validating | Applying | Integrating | Done | Failed | Cancelled),
        ) => format!(
            "not adopted: this execution is {}, past its delivery, and can no longer adopt a \
             Definition of Done; a worker that must deliver the new items needs a fresh execution",
            status.as_str()
        ),
        Some(Blocked) | None => "not adopted: this execution is held with no recorded origin \
            status; check again once the hold is resolved"
            .to_string(),
    }
}

/// What the worker must know once the DoD it was launched with is replaced.
pub fn dod_readopted_notice(lang: RoomLang, dod: &[crate::models::PlanningDodItem]) -> String {
    let items = dod
        .iter()
        .enumerate()
        .map(|(position, item)| format!("{}. {}", position + 1, item.sentence))
        .collect::<Vec<_>>()
        .join("\n");
    let count = dod.len();
    lang.pick(
format!(
            "**Definition of Done modifiée**\n\nLe principal a modifié la DoD de la tâche après \
             le lancement. Cette exécution a adopté la nouvelle DoD : `task_exec_deliver` attend \
             exactement {count} assertion(s) `dod_status`, dans cet ordre (le brief initial est \
             périmé) :\n\n{items}"
        ),
format!(
            "**Definition of Done changed**\n\nThe principal edited the task's DoD after launch. \
             This execution adopted the new DoD: `task_exec_deliver` expects exactly {count} \
             `dod_status` assertion(s), in this order (the original brief is out of date):\n\n{items}"
        ),
format!(
            "**Definition of Done modificada**\n\nEl principal modificó la DoD de la tarea después \
             del lanzamiento. Esta ejecución adoptó la nueva DoD: `task_exec_deliver` espera \
             exactamente {count} aserción(es) `dod_status`, en este orden (el brief inicial está \
             desactualizado):\n\n{items}"
        ),
format!(
            "**Definition of Done 已修改**\n\n主代理在启动后修改了该任务的 DoD。此执行已采用新的 \
             DoD：`task_exec_deliver` 恰好需要 {count} 条 `dod_status` 断言，并按此顺序（最初的 \
             brief 已过时）：\n\n{items}"
        ),
)
}

/// Journal what the launch-time toolchain smoke check found (KT-1246). The
/// record is an append-only event, so a re-provisioned attempt keeps its own
/// finding; readers take the latest.
pub fn record_toolchain_capabilities(
    conn: &Connection,
    exec_id: &str,
    capabilities: &crate::core::task_worker_env::ToolchainCapabilities,
    actor: &OrchestrationActor,
) -> Result<()> {
    record_execution_event(
        conn,
        exec_id,
        crate::core::task_worker_env::TOOLCHAIN_EVENT_ACTION,
        None,
        None,
        actor,
        serde_json::to_value(capabilities)?,
    )
}

/// The most recent toolchain capability record of an execution, if any.
pub fn latest_toolchain_capabilities(
    conn: &Connection,
    exec_id: &str,
) -> Result<Option<crate::core::task_worker_env::ToolchainCapabilities>> {
    let latest: Option<String> = conn
        .query_row(
            "SELECT changes_json FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 \
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![
                exec_id,
                crate::core::task_worker_env::TOOLCHAIN_EVENT_ACTION
            ],
            |row| row.get(0),
        )
        .optional()?;
    latest
        .map(|changes| serde_json::from_str(&changes).map_err(anyhow::Error::from))
        .transpose()
}

/// Journal how a lane started (KT-1250): where its target was seeded from and
/// how long its first build took, so the gain of a warm start is measurable.
/// A sibling of the capability record; readers take the latest.
pub fn record_lane_warm_start(
    conn: &Connection,
    exec_id: &str,
    record: &crate::core::task_worker_lane_warm::WarmStartRecord,
    actor: &OrchestrationActor,
) -> Result<()> {
    record_execution_event(
        conn,
        exec_id,
        crate::core::task_worker_lane_warm::WARM_START_EVENT_ACTION,
        None,
        None,
        actor,
        serde_json::to_value(record)?,
    )
}

/// Journal what the launch fetched into the host's dependency caches for the
/// worker's lock files (KT-1649): per lock file, the registries the fetch was
/// bounded to and how it ended. Append-only; readers take the latest.
pub fn record_dependency_fetch(
    conn: &Connection,
    exec_id: &str,
    record: &crate::core::task_worker_dep_fetch::DepFetchRecord,
    actor: &OrchestrationActor,
) -> Result<()> {
    record_execution_event(
        conn,
        exec_id,
        crate::core::task_worker_dep_fetch::DEP_FETCH_EVENT_ACTION,
        None,
        None,
        actor,
        serde_json::to_value(record)?,
    )
}

/// The most recent dependency-fetch record of an execution, if any.
pub fn latest_dependency_fetch(
    conn: &Connection,
    exec_id: &str,
) -> Result<Option<crate::core::task_worker_dep_fetch::DepFetchRecord>> {
    let latest: Option<String> = conn
        .query_row(
            "SELECT changes_json FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 \
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![
                exec_id,
                crate::core::task_worker_dep_fetch::DEP_FETCH_EVENT_ACTION
            ],
            |row| row.get(0),
        )
        .optional()?;
    latest
        .map(|changes| serde_json::from_str(&changes).map_err(anyhow::Error::from))
        .transpose()
}

/// `task_execution_events.action` of a validation's wait for a host build slot
/// (KT-1635). One event per state change, so the execution's progress shows
/// that the validation is queued behind first builds and for how long.
pub const VALIDATION_BUILD_QUEUE_EVENT_ACTION: &str = "validation_build_queue";

/// Journal where a validation stands on the host build gate (KT-1635):
/// `queued` (with the builds ahead), then `acquired` or `timed_out` (with how
/// long it waited).
pub fn record_validation_build_queue(
    conn: &Connection,
    exec_id: &str,
    changes: serde_json::Value,
    actor: &OrchestrationActor,
) -> Result<()> {
    record_execution_event(
        conn,
        exec_id,
        VALIDATION_BUILD_QUEUE_EVENT_ACTION,
        None,
        None,
        actor,
        changes,
    )
}

/// Journal what seeding a task worktree with the project's gitignored assets
/// did (KT-1438): which paths were cloned, refreshed, left alone or refused,
/// and why.
pub fn record_lane_seeds(
    conn: &Connection,
    exec_id: &str,
    record: &crate::core::task_worker_lane_seeds::LaneSeedsRecord,
    actor: &OrchestrationActor,
) -> Result<()> {
    record_execution_event(
        conn,
        exec_id,
        crate::core::task_worker_lane_seeds::LANE_SEEDS_EVENT_ACTION,
        None,
        None,
        actor,
        serde_json::to_value(record)?,
    )
}

/// The most recent lane-seeds record of an execution, if any.
pub fn latest_lane_seeds(
    conn: &Connection,
    exec_id: &str,
) -> Result<Option<crate::core::task_worker_lane_seeds::LaneSeedsRecord>> {
    let latest: Option<String> = conn
        .query_row(
            "SELECT changes_json FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 \
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![
                exec_id,
                crate::core::task_worker_lane_seeds::LANE_SEEDS_EVENT_ACTION
            ],
            |row| row.get(0),
        )
        .optional()?;
    latest
        .map(|changes| serde_json::from_str(&changes).map_err(anyhow::Error::from))
        .transpose()
}

/// The most recent lane-seeds record among a project's task executions, with
/// the execution it belongs to and when it was journalled (KT-1438): what the
/// project's settings show of how seeding last went.
pub fn latest_lane_seeds_for_project(
    conn: &Connection,
    project_id: &str,
) -> Result<
    Option<(
        String,
        String,
        crate::core::task_worker_lane_seeds::LaneSeedsRecord,
    )>,
> {
    let latest: Option<(String, String, String)> = conn
        .query_row(
            "SELECT e.task_execution_id, e.created_at, e.changes_json \
             FROM task_execution_events e \
             JOIN task_executions x ON x.id = e.task_execution_id \
             JOIN orchestration_runs r ON r.id = x.orchestration_run_id \
             WHERE r.project_id = ?1 AND e.action = ?2 \
             ORDER BY e.created_at DESC, e.rowid DESC LIMIT 1",
            params![
                project_id,
                crate::core::task_worker_lane_seeds::LANE_SEEDS_EVENT_ACTION
            ],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    latest
        .map(|(exec_id, at, changes)| {
            serde_json::from_str(&changes)
                .map(|record| (exec_id, at, record))
                .map_err(anyhow::Error::from)
        })
        .transpose()
}

/// The most recent warm-start record of an execution, if any.
pub fn latest_lane_warm_start(
    conn: &Connection,
    exec_id: &str,
) -> Result<Option<crate::core::task_worker_lane_warm::WarmStartRecord>> {
    let latest: Option<String> = conn
        .query_row(
            "SELECT changes_json FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 \
             ORDER BY created_at DESC, rowid DESC LIMIT 1",
            params![
                exec_id,
                crate::core::task_worker_lane_warm::WARM_START_EVENT_ACTION
            ],
            |row| row.get(0),
        )
        .optional()?;
    latest
        .map(|changes| serde_json::from_str(&changes).map_err(anyhow::Error::from))
        .transpose()
}

/// Action of the event that says a lane is warming (KT-1250): its first build
/// is queued or running and the worker is not dispatched yet.
const LANE_WARMING_ACTION: &str = "lane_warming";

/// Journal that the execution's lane started warming, with the longest the
/// warm-up may take before the worker starts regardless.
pub fn record_lane_warming(
    conn: &Connection,
    exec_id: &str,
    bound_secs: u64,
    actor: &OrchestrationActor,
) -> Result<()> {
    record_execution_event(
        conn,
        exec_id,
        LANE_WARMING_ACTION,
        None,
        None,
        actor,
        serde_json::json!({ "bound_secs": bound_secs }),
    )
}

/// Since when the execution's lane has been warming: the latest `lane_warming`
/// event not yet followed by a `lane_warm_start` record. `None` once the
/// warm-up has finished (or never started).
pub fn lane_warming_since(conn: &Connection, exec_id: &str) -> Result<Option<DateTime<Utc>>> {
    let since: Option<String> = conn
        .query_row(
            "SELECT created_at FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 \
               AND rowid > COALESCE((SELECT MAX(rowid) FROM task_execution_events \
                                      WHERE task_execution_id = ?1 AND action = ?3), 0) \
             ORDER BY rowid DESC LIMIT 1",
            params![
                exec_id,
                LANE_WARMING_ACTION,
                crate::core::task_worker_lane_warm::WARM_START_EVENT_ACTION
            ],
            |row| row.get(0),
        )
        .optional()?;
    Ok(since.map(parse_dt))
}

/// When the execution's lane last started warming: the latest `lane_warming`
/// event, whether or not the warm-up has finished since (KT-1637). `None` for
/// an execution that never deferred its warm-up.
pub fn lane_warming_started_at(conn: &Connection, exec_id: &str) -> Result<Option<DateTime<Utc>>> {
    let at: Option<String> = conn
        .query_row(
            "SELECT created_at FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 \
             ORDER BY rowid DESC LIMIT 1",
            params![exec_id, LANE_WARMING_ACTION],
            |row| row.get(0),
        )
        .optional()?;
    Ok(at.map(parse_dt))
}

/// KT-2226 — an execution whose lane is warming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarmingExecution {
    pub id: String,
    /// The latest `lane_warming` event ([`lane_warming_started_at`]).
    pub since: DateTime<Utc>,
    /// No warm-start record follows it yet ([`lane_warming_since`]): the
    /// warm-up itself has not ended (the smoke check after it is still part of
    /// the warming when the record exists).
    pub warm_up_open: bool,
}

/// KT-2226 — the executions whose lane is warming: still `Provisioning`, no
/// dispatch yet, and a deferred warm-up journalled.
pub fn list_warming_executions(conn: &Connection) -> Result<Vec<WarmingExecution>> {
    let ids = conn
        .prepare(
            "SELECT id FROM task_executions \
             WHERE status = ?1 AND dispatch_job_id IS NULL",
        )?
        .query_map(params![TaskExecutionStatus::Provisioning.as_str()], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut warming = Vec::new();
    for id in ids {
        if let Some(since) = lane_warming_started_at(conn, &id)? {
            let warm_up_open = lane_warming_since(conn, &id)?.is_some();
            warming.push(WarmingExecution {
                id,
                since,
                warm_up_open,
            });
        }
    }
    Ok(warming)
}

/// Action of the event that journals a warm-up given up on because one of its
/// steps outlived its bound (KT-2226).
pub const LANE_WARM_STALLED_ACTION: &str = "lane_warm_stalled";

/// One stalled warm-up, as [`record_lane_warm_stalled`] journals it.
#[derive(Debug, Clone, Copy)]
pub struct LaneWarmStall<'a> {
    /// The step stuck past its bound; `None` when no warm-up of the execution
    /// runs in this process any more (none is known to be stuck).
    pub step: Option<crate::models::WarmingStepKind>,
    /// For a warm-up gone from the process: the last step it finished.
    pub last_finished: Option<crate::models::WarmingStepKind>,
    /// How long the step was stuck, or the warm-up had been warming.
    pub stalled_ms: u64,
    /// What was done about it (`cold_dispatch` or `parked`).
    pub outcome: &'a str,
}

/// Journal that the warm-up of `exec_id` stalled. Returns how many stalls the
/// execution has on record, this one included (its rank: a resume keeps the
/// attempt, so a second park of one attempt is told apart by it).
pub fn record_lane_warm_stalled(
    conn: &Connection,
    exec_id: &str,
    stall: &LaneWarmStall<'_>,
    actor: &OrchestrationActor,
) -> Result<u64> {
    record_execution_event(
        conn,
        exec_id,
        LANE_WARM_STALLED_ACTION,
        None,
        None,
        actor,
        serde_json::json!({
            "step": stall.step,
            "last_finished_step": stall.last_finished,
            "stalled_ms": stall.stalled_ms,
            "outcome": stall.outcome,
        }),
    )?;
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_execution_events \
         WHERE task_execution_id = ?1 AND action = ?2",
        params![exec_id, LANE_WARM_STALLED_ACTION],
        |row| row.get(0),
    )?;
    Ok(count.max(0) as u64)
}

/// Action of the event that times one sub-step of the warming phase (KT-1637).
const WARMING_STEP_ACTION: &str = "lane_warming_step";

/// Journal how long one sub-step of the warming phase took. The steps timed
/// inside the lane warm-up itself travel in its `lane_warm_start` record; this
/// is for the ones the launch runs around it (worktree creation, lane seeds,
/// the smoke check).
pub fn record_warming_step(
    conn: &Connection,
    exec_id: &str,
    step: crate::models::WarmingStepKind,
    duration_ms: u64,
    actor: &OrchestrationActor,
) -> Result<()> {
    record_execution_event(
        conn,
        exec_id,
        WARMING_STEP_ACTION,
        None,
        None,
        actor,
        serde_json::json!({ "step": step, "duration_ms": duration_ms }),
    )
}

/// The journalled warming steps of an execution, the latest of each kind (a
/// resumed execution runs a step again), in journal order of that latest run.
pub fn latest_warming_steps(
    conn: &Connection,
    exec_id: &str,
) -> Result<Vec<crate::models::TaskExecutionWarmingStep>> {
    let mut stmt = conn.prepare(
        "SELECT changes_json FROM task_execution_events \
         WHERE task_execution_id = ?1 AND action = ?2 ORDER BY rowid ASC",
    )?;
    let rows = stmt.query_map(params![exec_id, WARMING_STEP_ACTION], |row| {
        row.get::<_, String>(0)
    })?;
    let mut steps: Vec<crate::models::TaskExecutionWarmingStep> = Vec::new();
    for changes in rows {
        let step: crate::models::TaskExecutionWarmingStep = serde_json::from_str(&changes?)?;
        steps.retain(|known| known.step != step.step);
        steps.push(step);
    }
    Ok(steps)
}

const WORKER_SCOPE_REANCHORED: &str = "worker_scope_reanchored";

/// The prelocalized scope the execution was launched with. Re-anchoring
/// rewrites `worker_scope_json`, so its first journal entry keeps the original.
pub fn launch_worker_scope(
    conn: &Connection,
    exec_id: &str,
) -> Result<Option<crate::models::TaskWorkerScope>> {
    let first: Option<String> = conn
        .query_row(
            "SELECT changes_json FROM task_execution_events \
             WHERE task_execution_id = ?1 AND action = ?2 \
             ORDER BY created_at ASC, rowid ASC LIMIT 1",
            params![exec_id, WORKER_SCOPE_REANCHORED],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(changes) = first {
        let changes: serde_json::Value = serde_json::from_str(&changes)?;
        return Ok(Some(serde_json::from_value(changes["original"].clone())?));
    }
    Ok(get_task_execution(conn, exec_id)?.and_then(|execution| execution.worker_scope))
}

/// Persist a re-anchored prelocalized scope and journal it atomically.
pub fn reanchor_execution_worker_scope(
    conn: &Connection,
    exec_id: &str,
    scope: &crate::models::TaskWorkerScope,
    actor: &OrchestrationActor,
    changes: serde_json::Value,
) -> Result<()> {
    in_savepoint(conn, |conn| {
        let updated = conn.execute(
            "UPDATE task_executions SET worker_scope_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![
                exec_id,
                serde_json::to_string(scope)?,
                Utc::now().to_rfc3339()
            ],
        )?;
        anyhow::ensure!(
            updated == 1,
            "execution vanished before its scope was re-anchored"
        );
        record_execution_event(
            conn,
            exec_id,
            WORKER_SCOPE_REANCHORED,
            None,
            None,
            actor,
            changes,
        )
    })
}

const VALIDATIONS_REPLACED: &str = "validations_replaced";

/// What replacing an execution's validations did. `previous` is what the run
/// carried until now, so the caller can show the swap without reading the journal.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ValidationsReplacement {
    pub previous: Vec<ValidationSpec>,
    pub validations: Vec<ValidationSpec>,
    /// `false` when the requested set equals the current one: nothing was
    /// written, and no journal entry pretends otherwise.
    pub changed: bool,
}

/// Replace the mechanical gates an existing execution will be integrated with,
/// without relaunching it, and journal the swap with the actor and the reason.
///
/// Refused when the swap would be unsafe or meaningless:
///   • a lane the warm-skip rule left cold (KT-1980) and a new gate that starts
///     a build — it would run cold into its timeout;
///   • a terminal execution — its history is closed;
///   • `Integrating` / `Validating` / `Applying` — the integration saga read the
///     run's gates when it started, so a swap now would not be the set it runs;
///   • a campaign run — its gates are the campaign's policy, shared by every
///     execution of that run, not this execution's to change.
///
/// Earlier validation results stay where they are: they are evidence about the
/// commands that were once required, and `assert_execution_can_finish` only asks
/// for a pass of each CURRENT gate on the exact candidate. The caller has
/// already held `validations` to the launch boundary's rules.
pub fn replace_execution_validations(
    conn: &Connection,
    exec_id: &str,
    validations: &[ValidationSpec],
    actor: &OrchestrationActor,
    reason: &str,
) -> Result<ValidationsReplacement> {
    in_savepoint(conn, |conn| {
        let execution = get_task_execution(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("execution not found or caller is not its principal"))?;
        if execution.status.is_terminal() {
            bail!(
                "execution is {}: its validations can no longer change",
                execution.status.as_str()
            );
        }
        if matches!(
            execution.status,
            TaskExecutionStatus::Integrating
                | TaskExecutionStatus::Validating
                | TaskExecutionStatus::Applying
        ) {
            bail!(
                "execution is {}: an integration is running with the validations it started with; \
                 retry once it settles",
                execution.status.as_str()
            );
        }
        let run = get_orchestration_run(conn, &execution.orchestration_run_id)?
            .ok_or_else(|| anyhow::anyhow!("orchestration run not found"))?;
        if run.kind != OrchestrationRunKind::SingleTask {
            bail!(
                "execution belongs to campaign run {}: its validations are the campaign's policy, \
                 shared by every execution of the run",
                run.id
            );
        }
        let previous = run.validations;
        let same = |left: &[ValidationSpec], right: &[ValidationSpec]| {
            serde_json::to_value(left).ok() == serde_json::to_value(right).ok()
        };
        if same(&previous, validations) {
            return Ok(ValidationsReplacement {
                previous,
                validations: validations.to_vec(),
                changed: false,
            });
        }
        // KT-1980 — a lane the warm-skip rule left cold cannot take a gate that
        // starts a build: it would compile from nothing and run into its timeout
        // in silence. Refused, with why; warming it here is the launch's job.
        if let Some(skip) = latest_lane_warm_start(conn, exec_id)
            .ok()
            .flatten()
            .and_then(|record| record.skipped_by_validations)
        {
            let commands: Vec<String> = validations
                .iter()
                .map(|spec| spec.command.clone())
                .collect();
            if let Some(why) = skip.refusal_for(&commands) {
                bail!(
                    "this execution's lane was not warmed ({}); {why}: on that cold lane it \
                     would compile everything from nothing and run into its timeout. Keep \
                     gates that start no build, or relaunch the task with these validations \
                     so its lane is warmed",
                    skip.reason
                );
            }
        }
        let now = Utc::now().to_rfc3339();
        let updated = conn.execute(
            "UPDATE orchestration_runs SET validation_json = ?2, updated_at = ?3 WHERE id = ?1",
            params![run.id, serde_json::to_string(validations)?, now],
        )?;
        anyhow::ensure!(
            updated == 1,
            "run vanished before its validations were replaced"
        );
        record_execution_event(
            conn,
            exec_id,
            VALIDATIONS_REPLACED,
            // Not a transition: the status is unchanged, and a from/to pair
            // would read as one to anything scanning the journal for moves.
            None,
            None,
            actor,
            serde_json::json!({
                "previous": previous,
                "validations": validations,
                "reason": reason,
            }),
        )?;
        Ok(ValidationsReplacement {
            previous,
            validations: validations.to_vec(),
            changed: true,
        })
    })
}

// ─── Review-round limit (KT-1345) ────────────────────────────────────────────

const REVIEW_ROUNDS_EXTENDED: &str = "review_rounds_extended";

/// How an existing execution's review-round limit is raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewRoundsExtension {
    /// N more rounds on top of the current limit.
    By(u32),
    /// Lift the cap altogether.
    Unlimited,
}

impl ReviewRoundsExtension {
    /// The `extend_review_rounds` argument: an integer ≥ 1 (rounds to add) or
    /// `"unlimited"`. Anything else is refused.
    pub fn parse(value: &serde_json::Value) -> Result<Self, String> {
        match value {
            serde_json::Value::String(text) if text.trim().eq_ignore_ascii_case("unlimited") => {
                Ok(Self::Unlimited)
            }
            serde_json::Value::Number(number) => number
                .as_u64()
                .filter(|n| (1..=u64::from(crate::models::MAX_REVIEW_ROUNDS_INTEGER)).contains(n))
                .map(|n| Self::By(n as u32))
                .ok_or_else(Self::refusal),
            _ => Err(Self::refusal()),
        }
    }

    fn refusal() -> String {
        format!(
            "extend_review_rounds must be the number of rounds to add (1 to {}), or \"unlimited\"",
            crate::models::MAX_REVIEW_ROUNDS_INTEGER
        )
    }
}

/// What [`extend_review_rounds`] changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewRoundsExtended {
    pub previous_limit: u32,
    pub max_review_rounds: u32,
    pub review_rounds: u32,
    /// The execution was parked in `Escalated` by this very limit: raising it
    /// is not enough, the worker still has to be given its findings again.
    pub escalated_by_review_budget: bool,
    /// The campaign's token budget is spent: the limit was raised, but no further
    /// worker attempt may be scheduled, so the caller must not re-offer.
    pub token_budget_stop: Option<TokenBudgetStop>,
}

/// Raise the review-round limit of ONE existing, non-terminal execution
/// (KT-1345), journaled with its actor and reason. The cap is per execution
/// (`task_executions.max_review_rounds`), so a campaign's other tasks keep the
/// run's value. Extending an execution that already has no cap is refused
/// rather than reported as a change.
pub fn extend_review_rounds(
    conn: &Connection,
    exec_id: &str,
    extension: ReviewRoundsExtension,
    actor: &OrchestrationActor,
    reason: &str,
) -> Result<ReviewRoundsExtended> {
    in_savepoint(conn, |conn| {
        let execution = get_task_execution(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("execution not found or caller is not its principal"))?;
        // KT-1646 — raising the limit re-offers the execution to its worker.
        crate::core::checkout_release::ensure_not_being_released(exec_id)?;
        if execution.status.is_terminal() {
            bail!(
                "execution is {}: its review-round limit can no longer change",
                execution.status.as_str()
            );
        }
        let previous = execution.max_review_rounds;
        if previous == crate::models::UNLIMITED_REVIEW_ROUNDS {
            bail!("execution already has no review-round limit");
        }
        let next = match extension {
            ReviewRoundsExtension::Unlimited => crate::models::UNLIMITED_REVIEW_ROUNDS,
            ReviewRoundsExtension::By(n) => previous
                .checked_add(n)
                .filter(|next| *next < crate::models::UNLIMITED_REVIEW_ROUNDS)
                .ok_or_else(|| anyhow::anyhow!("the review-round limit would overflow"))?,
        };
        let escalated_by_review_budget = execution.status == TaskExecutionStatus::Escalated && {
            // The LATEST entry into `Escalated`, whoever caused it: the review-budget path
            // journals its `escalated` event right after the transition, a watchdog or quota
            // escalation only leaves the bare transition, so an older budget escalation never
            // speaks for a newer stall.
            let last: Option<String> = conn
                .query_row(
                    "SELECT changes_json FROM task_execution_events \
                     WHERE task_execution_id = ?1 AND (action = 'escalated' \
                        OR (action = 'transition' AND to_status = 'Escalated')) \
                     ORDER BY created_at DESC, rowid DESC LIMIT 1",
                    [exec_id],
                    |row| row.get(0),
                )
                .optional()?;
            last.and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok())
                .is_some_and(|changes| changes["reason"] == "review_budget_exhausted")
        };
        let token_budget_stop = execution_token_budget_stop(conn, exec_id)?;
        let updated = conn.execute(
            "UPDATE task_executions SET max_review_rounds = ?2, updated_at = ?3 WHERE id = ?1",
            params![exec_id, next as i64, Utc::now().to_rfc3339()],
        )?;
        anyhow::ensure!(
            updated == 1,
            "execution vanished before its limit was raised"
        );
        record_execution_event(
            conn,
            exec_id,
            REVIEW_ROUNDS_EXTENDED,
            None,
            None,
            actor,
            serde_json::json!({
                "previous_limit": crate::models::review_limit_json(previous),
                "max_review_rounds": crate::models::review_limit_json(next),
                "review_rounds": execution.review_rounds,
                "reason": reason,
                "escalated_by_review_budget": escalated_by_review_budget,
                // The durable stop reason: the limit rose, the worker was not re-offered.
                "token_budget": token_budget_stop.map(|stop| stop.json()),
            }),
        )?;
        Ok(ReviewRoundsExtended {
            previous_limit: previous,
            max_review_rounds: next,
            review_rounds: execution.review_rounds,
            escalated_by_review_budget,
            token_budget_stop,
        })
    })
}

// ─── Validation runs ─────────────────────────────────────────────────────────

/// Record a validation run against the exact candidate commit (ADR §6). The
/// `exit_code` is the verdict; the caller derives pass/fail via `passed()`.
pub fn record_validation_run(
    conn: &Connection,
    exec_id: &str,
    candidate_merge_sha: Option<&str>,
    spec: &ValidationSpec,
    exit_code: Option<i32>,
    duration_ms: Option<i64>,
    output: Option<&str>,
) -> Result<TaskExecutionValidationRun> {
    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO task_execution_validation_runs \
         (id, task_execution_id, candidate_merge_sha, command, exit_code, duration_ms, \
          output, quick_exec_id, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            id,
            exec_id,
            candidate_merge_sha,
            spec.command,
            exit_code.map(|v| v as i64),
            duration_ms,
            output,
            spec.quick_exec_id,
            now,
        ],
    )?;
    Ok(TaskExecutionValidationRun {
        id,
        task_execution_id: exec_id.to_string(),
        candidate_merge_sha: candidate_merge_sha.map(str::to_string),
        command: spec.command.clone(),
        exit_code,
        duration_ms,
        output: output.map(str::to_string),
        quick_exec_id: spec.quick_exec_id.clone(),
        created_at: parse_dt(now),
    })
}

/// KT-1727 — the event journalling the phases cargo printed for one validation run.
pub const VALIDATION_BUILD_EVENT_ACTION: &str = "validation_build";

/// Journal the compile and test phases of validation run `run_id` (KT-1727), so
/// what a lot's validations cost can be compared with the next lot's.
pub fn record_validation_build(
    conn: &Connection,
    exec_id: &str,
    run_id: &str,
    build: &crate::models::BuildMeasure,
    actor: &OrchestrationActor,
) -> Result<()> {
    let mut changes = serde_json::to_value(build)?;
    changes["validation_run_id"] = run_id.into();
    record_execution_event(
        conn,
        exec_id,
        VALIDATION_BUILD_EVENT_ACTION,
        None,
        None,
        actor,
        changes,
    )
}

/// The journalled phases of an execution's validation runs, by run id.
pub fn validation_builds(
    conn: &Connection,
    exec_id: &str,
) -> Result<std::collections::HashMap<String, crate::models::BuildMeasure>> {
    let mut stmt = conn.prepare(
        "SELECT changes_json FROM task_execution_events \
         WHERE task_execution_id = ?1 AND action = ?2 ORDER BY rowid ASC",
    )?;
    let rows = stmt
        .query_map(params![exec_id, VALIDATION_BUILD_EVENT_ACTION], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut builds = std::collections::HashMap::new();
    for changes in rows {
        let value: serde_json::Value = serde_json::from_str(&changes)?;
        let Some(run_id) = value["validation_run_id"].as_str().map(str::to_string) else {
            continue;
        };
        builds.insert(run_id, serde_json::from_value(value)?);
    }
    Ok(builds)
}

/// KT-1727 — how long the execution's warm-ups waited for a slot of the host
/// build gate, summed; `None` when no warm-up was journalled.
pub fn lane_gate_wait_ms(conn: &Connection, exec_id: &str) -> Result<Option<u64>> {
    let mut stmt = conn.prepare(
        "SELECT changes_json FROM task_execution_events \
         WHERE task_execution_id = ?1 AND action = ?2",
    )?;
    let records = stmt
        .query_map(
            params![
                exec_id,
                crate::core::task_worker_lane_warm::WARM_START_EVENT_ACTION
            ],
            |row| row.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    // Summed here, saturating: SQLite's SUM fails on an overflow.
    let waited = records.iter().fold(0_u64, |total, changes| {
        let queued = serde_json::from_str::<serde_json::Value>(changes)
            .ok()
            .and_then(|record| record["queued_ms"].as_u64())
            .unwrap_or(0);
        total.saturating_add(queued)
    });
    Ok((!records.is_empty()).then_some(waited))
}

/// A successful validation is immutable evidence for one exact candidate. A
/// recovery may restart between two commands, so it must not append a second
/// row for a command that already completed for that same candidate.
pub fn has_passing_validation_run(
    conn: &Connection,
    exec_id: &str,
    candidate_merge_sha: &str,
    spec: &ValidationSpec,
) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_execution_validation_runs \
         WHERE task_execution_id = ?1 AND candidate_merge_sha = ?2 \
           AND command = ?3 AND quick_exec_id IS ?4 AND exit_code = 0)",
        params![
            exec_id,
            candidate_merge_sha,
            spec.command,
            spec.quick_exec_id
        ],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

pub fn list_validation_runs(
    conn: &Connection,
    exec_id: &str,
) -> Result<Vec<TaskExecutionValidationRun>> {
    let mut stmt = conn.prepare(
        "SELECT id, task_execution_id, candidate_merge_sha, command, exit_code, \
                duration_ms, output, quick_exec_id, created_at \
         FROM task_execution_validation_runs WHERE task_execution_id = ?1 \
         ORDER BY created_at ASC, rowid ASC",
    )?;
    let runs = stmt
        .query_map(params![exec_id], row_to_validation)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(runs)
}

// ─── Lineage ─────────────────────────────────────────────────────────────────

/// Resolve the whole lineage chain in one query (DoD-4): OrchestrationRun →
/// TaskExecution → task → parent/sub-discussion → workspace, without rebuilding
/// it from chat messages.
pub fn get_execution_lineage(
    conn: &Connection,
    exec_id: &str,
) -> Result<Option<TaskExecutionLineage>> {
    let sql = format!(
        "SELECT {cols}, r.kind, t.task_number, t.title, dw.canonical_path \
         FROM task_executions te \
         JOIN orchestration_runs r ON r.id = te.orchestration_run_id \
         JOIN planning_tasks t ON t.id = te.task_id \
         LEFT JOIN discussion_workspaces dw ON dw.id = te.workspace_id \
         WHERE te.id = ?1",
        cols = EXEC_COLS
            .split(", ")
            .map(|c| format!("te.{c}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let lineage = conn
        .query_row(&sql, params![exec_id], |row| {
            let execution = row_to_execution(row)?;
            // EXEC_COLS spans indices 0..=34 (35 columns); the JOIN columns follow.
            let kind: String = row.get(35)?;
            let task_number: i64 = row.get(36)?;
            let task_title: String = row.get(37)?;
            let workspace_canonical_path: Option<String> = row.get(38)?;
            Ok(TaskExecutionLineage {
                parent_discussion_id: execution.parent_discussion_id.clone(),
                sub_discussion_id: execution.sub_discussion_id.clone(),
                orchestration_run_kind: OrchestrationRunKind::from_str(&kind).unwrap_or_default(),
                task_reference: format!("KT-{task_number}"),
                task_title,
                workspace_canonical_path,
                execution,
            })
        })
        .optional()
        .map_err(anyhow::Error::from)?;
    if let Some(lineage) = lineage.as_ref() {
        validate_worker_connection(conn, &lineage.execution)?;
    }
    Ok(lineage)
}

/// Compact execution-to-discussion edges for sidebar grouping. The relation is
/// sourced from `task_executions` itself; `discussions.workflow_run_id` remains
/// reserved for its FK to the distinct workflow engine aggregate.
pub fn list_execution_discussion_links(
    conn: &Connection,
) -> Result<Vec<crate::models::ExecutionDiscussionLink>> {
    let mut statement = conn.prepare(
        "SELECT te.id, te.orchestration_run_id, te.task_id, t.task_number, t.title, \
                te.parent_discussion_id, te.sub_discussion_id, te.status, te.dispatch_job_id \
           FROM task_executions te \
           JOIN planning_tasks t ON t.id = te.task_id \
          WHERE te.sub_discussion_id IS NOT NULL \
          ORDER BY te.created_at ASC, te.id ASC",
    )?;
    let rows = statement
        .query_map([], |row| {
            let status: String = row.get(7)?;
            Ok(crate::models::ExecutionDiscussionLink {
                execution_id: row.get(0)?,
                orchestration_run_id: row.get(1)?,
                task_id: row.get(2)?,
                task_reference: format!("KT-{}", row.get::<_, i64>(3)?),
                task_title: row.get(4)?,
                parent_discussion_id: row.get(5)?,
                sub_discussion_id: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
                status: TaskExecutionStatus::from_str(&status)
                    .unwrap_or(TaskExecutionStatus::Interrupted),
                dispatch_job_id: row.get(8)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

// ─── Recovery / resilience (KT-322) ────────────────────────────────────────

fn recovery_row(row: &Row) -> rusqlite::Result<TaskExecutionRecovery> {
    let action: String = row.get(1)?;
    Ok(TaskExecutionRecovery {
        task_execution_id: row.get(0)?,
        recovery_action: ExecutionRecoveryAction::from_str(&action).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(1, rusqlite::types::Type::Text, error.into())
        })?,
        recovery_reason: row.get(2)?,
        last_activity_at: parse_dt(row.get(3)?),
        total_deadline_at: parse_opt_dt(row.get(4)?),
        activity_deadline_at: parse_opt_dt(row.get(5)?),
        review_deadline_at: parse_opt_dt(row.get(6)?),
        human_wait_started_at: parse_opt_dt(row.get(7)?),
        assignment_generation: row.get::<_, i64>(8)?.max(0) as u32,
        watchdog_redispatches: row.get::<_, i64>(9)?.max(0) as u32,
        pending: row.get::<_, i64>(10)? != 0,
        updated_at: parse_dt(row.get(11)?),
    })
}

pub use super::execution_activity::{
    default_activity_timeout_secs, default_review_timeout_secs, discussion_has_cli_worker,
    execution_dod_sentence, note_dispatch_activity, note_room_activity, touch_execution_activity,
    DEFAULT_ACTIVITY_TIMEOUT_SECS, DEFAULT_REVIEW_TIMEOUT_SECS,
};
use super::execution_activity::{
    effective_activity_secs, effective_review_secs, timeout_secs_from_env,
};

/// How long a single tool call (a cold `cargo build`, a full test suite) may
/// run before the worker counts as silent again.
const TOOL_IN_FLIGHT_CAP_ENV: &str = "KRONN_TASK_TOOL_IN_FLIGHT_CAP_SECS";
const DEFAULT_TOOL_IN_FLIGHT_CAP_SECS: u32 = 2 * 60 * 60;

pub fn tool_in_flight_cap_secs() -> u32 {
    crate::core::child_env::var(TOOL_IN_FLIGHT_CAP_ENV)
        .ok()
        .and_then(|value| value.trim().parse::<u32>().ok())
        .filter(|seconds| *seconds > 0)
        .unwrap_or(DEFAULT_TOOL_IN_FLIGHT_CAP_SECS)
}

/// A tool that started and has not finished is activity: a worker compiling
/// for 25 minutes is busy, not silent. Past the cap it is treated as hung.
fn tool_in_flight(phase: Option<&str>, started: Option<DateTime<Utc>>, now: DateTime<Utc>) -> bool {
    phase == Some("tool_activity")
        && started.is_some_and(|started| {
            started + chrono::Duration::seconds(i64::from(tool_in_flight_cap_secs())) > now
        })
}

/// KT-1689 — how long a `Working` execution may wait for its worker's turn (the
/// task-worker cap, the agent caps) before the principal is told. The wait is not
/// silence, so it never interrupts: it raises one event per dispatch.
pub const DEFAULT_QUEUE_TIMEOUT_SECS: u32 = 6 * 60 * 60;
const QUEUE_TIMEOUT_ENV: &str = "KRONN_TASK_QUEUE_TIMEOUT_SECS";

/// Global queue deadline (`KRONN_TASK_QUEUE_TIMEOUT_SECS`).
pub(crate) fn default_queue_timeout_secs() -> u32 {
    timeout_secs_from_env(QUEUE_TIMEOUT_ENV, DEFAULT_QUEUE_TIMEOUT_SECS)
}

/// Whether the queue deadline already alerted for this dispatch. One event per
/// dispatch: a resumed execution queues a new dispatch and is told again.
fn queue_wait_reported(conn: &Connection, exec_id: &str, dispatch_id: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM orchestration_reconciliation_events \
         WHERE subject_kind = 'execution' AND subject_id = ?1 \
           AND action = 'queue_wait_timeout' \
           AND json_extract(details_json, '$.dispatch_id') = ?2)",
        params![exec_id, dispatch_id],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

pub fn get_resilience_policy(
    conn: &Connection,
    run_id: &str,
) -> Result<OrchestrationResiliencePolicy> {
    conn.query_row(
        "SELECT activity_timeout_secs, review_timeout_secs, human_wait_timeout_secs, \
                cancellation_cleanup_policy \
         FROM orchestration_run_resilience_policy WHERE orchestration_run_id = ?1",
        [run_id],
        |row| {
            let cleanup: String = row.get(3)?;
            let cancellation_cleanup_policy = match cleanup.as_str() {
                "preserve" => CancellationCleanupPolicy::Preserve,
                "remove_if_clean" => CancellationCleanupPolicy::RemoveIfClean,
                other => {
                    return Err(rusqlite::Error::FromSqlConversionFailure(
                        3,
                        rusqlite::types::Type::Text,
                        format!("unknown cancellation cleanup policy: {other}").into(),
                    ))
                }
            };
            Ok(OrchestrationResiliencePolicy {
                activity_timeout_secs: row.get::<_, Option<i64>>(0)?.map(|value| value as u32),
                review_timeout_secs: row.get::<_, Option<i64>>(1)?.map(|value| value as u32),
                human_wait_timeout_secs: row.get::<_, Option<i64>>(2)?.map(|value| value as u32),
                cancellation_cleanup_policy,
            })
        },
    )
    .optional()
    .map(|value| value.unwrap_or_default())
    .map_err(Into::into)
}

pub fn set_resilience_policy(
    conn: &Connection,
    run_id: &str,
    policy: &OrchestrationResiliencePolicy,
) -> Result<()> {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO orchestration_run_resilience_policy (\
             orchestration_run_id, activity_timeout_secs, review_timeout_secs, \
             human_wait_timeout_secs, cancellation_cleanup_policy, created_at, updated_at\
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6) \
         ON CONFLICT(orchestration_run_id) DO UPDATE SET \
             activity_timeout_secs = excluded.activity_timeout_secs, \
             review_timeout_secs = excluded.review_timeout_secs, \
             human_wait_timeout_secs = excluded.human_wait_timeout_secs, \
             cancellation_cleanup_policy = excluded.cancellation_cleanup_policy, \
             updated_at = excluded.updated_at",
        params![
            run_id,
            policy.activity_timeout_secs,
            policy.review_timeout_secs,
            policy.human_wait_timeout_secs,
            policy.cancellation_cleanup_policy.as_str(),
            now,
        ],
    )?;
    Ok(())
}

pub fn get_execution_recovery(
    conn: &Connection,
    exec_id: &str,
) -> Result<Option<TaskExecutionRecovery>> {
    conn.query_row(
        "SELECT task_execution_id, recovery_action, recovery_reason, last_activity_at, \
                total_deadline_at, activity_deadline_at, review_deadline_at, \
                human_wait_started_at, assignment_generation, watchdog_redispatches, \
                pending, updated_at \
         FROM task_execution_recovery WHERE task_execution_id = ?1",
        [exec_id],
        recovery_row,
    )
    .optional()
    .map_err(Into::into)
}

/// Persist the reconciler's decision and all four independent clocks. The
/// business execution remains `Interrupted` until a guarded resume consumes it.
pub fn set_execution_recovery(
    conn: &Connection,
    execution: &TaskExecution,
    run: &OrchestrationRun,
    action: ExecutionRecoveryAction,
    reason: &str,
) -> Result<TaskExecutionRecovery> {
    let now = Utc::now();
    let policy = get_resilience_policy(conn, &run.id)?;
    let total_deadline = run
        .timeout_secs
        .map(|seconds| execution.created_at + chrono::Duration::seconds(i64::from(seconds)));
    let activity_deadline = effective_activity_secs(
        policy.activity_timeout_secs.map(i64::from),
        execution.status,
    )
    .map(|seconds| now + chrono::Duration::seconds(seconds));
    let review_deadline =
        if execution.interrupted_from_status == Some(TaskExecutionStatus::AwaitingReview) {
            Some(
                now + chrono::Duration::seconds(effective_review_secs(
                    policy.review_timeout_secs.map(i64::from),
                )),
            )
        } else {
            None
        };
    let human_wait_started = if matches!(
        action,
        ExecutionRecoveryAction::AwaitHuman
            | ExecutionRecoveryAction::BlockMissingWorkspace
            | ExecutionRecoveryAction::BlockMissingDiscussion
            | ExecutionRecoveryAction::BlockAgentUnavailable
            | ExecutionRecoveryAction::BlockDirtyTarget
    ) {
        Some(now)
    } else {
        None
    };
    conn.execute(
        "INSERT INTO task_execution_recovery (\
             task_execution_id, recovery_action, recovery_reason, last_activity_at, \
             total_deadline_at, activity_deadline_at, review_deadline_at, \
             human_wait_started_at, assignment_generation, pending, updated_at\
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, 1, ?4) \
         ON CONFLICT(task_execution_id) DO UPDATE SET \
             recovery_action = excluded.recovery_action, recovery_reason = excluded.recovery_reason, \
             total_deadline_at = excluded.total_deadline_at, \
             activity_deadline_at = excluded.activity_deadline_at, \
             review_deadline_at = excluded.review_deadline_at, \
             human_wait_started_at = excluded.human_wait_started_at, \
             pending = 1, \
             updated_at = excluded.updated_at",
        params![
            execution.id,
            action.as_str(),
            reason,
            now.to_rfc3339(),
            total_deadline.map(|value| value.to_rfc3339()),
            activity_deadline.map(|value| value.to_rfc3339()),
            review_deadline.map(|value| value.to_rfc3339()),
            human_wait_started.map(|value| value.to_rfc3339()),
        ],
    )?;
    record_reconciliation_event(
        conn,
        "execution",
        &execution.id,
        "classified",
        serde_json::json!({ "action": action.as_str(), "reason": reason }),
    )?;
    get_execution_recovery(conn, &execution.id)?
        .ok_or_else(|| anyhow::anyhow!("recovery decision vanished after upsert"))
}

/// Expired clocks with their precise semantic kind. Human waits are reported,
/// never auto-cancelled by this query; the watchdog decides policy explicitly.
pub fn expired_execution_timeouts(
    conn: &Connection,
    now: DateTime<Utc>,
) -> Result<Vec<(String, ExecutionTimeoutKind)>> {
    let mut stmt = conn.prepare(
        "SELECT r.task_execution_id, e.status, r.total_deadline_at, \
                r.activity_deadline_at, r.review_deadline_at, r.human_wait_started_at, \
                p.human_wait_timeout_secs, d.status, d.progress_phase, d.last_progress_at, \
                d.id, d.created_at \
         FROM task_execution_recovery r \
         JOIN task_executions e ON e.id = r.task_execution_id \
         LEFT JOIN orchestration_run_resilience_policy p \
           ON p.orchestration_run_id = e.orchestration_run_id \
         LEFT JOIN agent_dispatch_jobs d \
           ON d.id = e.dispatch_job_id AND d.status IN ('Running', 'Pending') \
         WHERE e.status NOT IN ('Done', 'Failed', 'Cancelled')",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, Option<i64>>(6)?,
            row.get::<_, Option<String>>(7)?,
            row.get::<_, Option<String>>(8)?,
            row.get::<_, Option<String>>(9)?,
            row.get::<_, Option<String>>(10)?,
            row.get::<_, Option<String>>(11)?,
        ))
    })?;
    let mut expired = Vec::new();
    for row in rows {
        let (
            id,
            status,
            total,
            activity,
            review,
            human_since,
            human_secs,
            dispatch_status,
            running_phase,
            running_phase_at,
            dispatch_id,
            queued_since,
        ) = row?;
        let parse = |value: Option<String>| value.map(parse_dt);
        // KT-1689 — a `Pending` dispatch is the worker's queue (the task-worker
        // cap, the agent's or the host's caps): the worker has not started, so
        // it cannot be silent. Only a `Running` job carries a tool in flight.
        let queued = dispatch_status.as_deref() == Some("Pending");
        let (phase, phase_at) = if queued {
            (None, None)
        } else {
            (running_phase, running_phase_at)
        };
        if parse(total).is_some_and(|deadline| deadline <= now) {
            expired.push((id, ExecutionTimeoutKind::TotalDuration));
        } else if status == TaskExecutionStatus::AwaitingReview.as_str()
            && parse(review).is_some_and(|deadline| deadline <= now)
        {
            expired.push((id, ExecutionTimeoutKind::ReviewWait));
        } else if let (Some(since), Some(seconds)) = (parse(human_since), human_secs) {
            if since + chrono::Duration::seconds(seconds) <= now {
                expired.push((id, ExecutionTimeoutKind::HumanWait));
            }
        } else if status == TaskExecutionStatus::Working.as_str() && queued {
            // The queue has its own, much longer deadline, and it only alerts.
            if let (Some(dispatch_id), Some(since)) = (dispatch_id.as_deref(), parse(queued_since))
            {
                if since + chrono::Duration::seconds(i64::from(default_queue_timeout_secs())) <= now
                    && !queue_wait_reported(conn, &id, dispatch_id)?
                {
                    expired.push((id, ExecutionTimeoutKind::QueueWait));
                }
            }
        } else if status == TaskExecutionStatus::Working.as_str()
            && parse(activity).is_some_and(|deadline| deadline <= now)
            && !tool_in_flight(phase.as_deref(), phase_at.map(parse_dt), now)
        {
            // Only a worker that owes work can be silent. A delivered attempt
            // (`AwaitingReview`) or a parked one is never an activity timeout.
            expired.push((id, ExecutionTimeoutKind::Activity));
        }
    }
    Ok(expired)
}

/// Why the `Pending` dispatch of `exec_id` waits and where it stands: the
/// durable `task_worker_limit:<running>/<cap>` reason and the queue position.
fn queue_wait_state(conn: &Connection, exec_id: &str) -> Result<(Option<String>, Option<u32>)> {
    let Some(dispatch_id) = get_task_execution(conn, exec_id)?.and_then(|e| e.dispatch_job_id)
    else {
        return Ok((None, None));
    };
    let Some(job) = crate::db::agent_dispatch::get(conn, &dispatch_id)? else {
        return Ok((None, None));
    };
    let reason = job.progress_detail.filter(|detail| {
        job.progress_phase.as_deref() == Some("queued")
            && detail.starts_with(crate::db::agent_dispatch::TASK_WORKER_QUEUED_DETAIL_PREFIX)
    });
    let position = crate::db::agent_dispatch::task_worker_queue_position(conn, &dispatch_id)?;
    Ok((reason, position))
}

/// Alert the principal room that an execution needs a decision, without
/// deciding for it. The message names the execution, its child room and the
/// concrete options; it is posted in the transaction that parked the row.
fn notify_principal_of_timeout(
    conn: &Connection,
    exec_id: &str,
    kind: ExecutionTimeoutKind,
    timeout_secs: Option<i64>,
    evidence: SilenceEvidence,
) -> Result<()> {
    let context: Option<(String, Option<String>, i64, String)> = conn
        .query_row(
            "SELECT e.parent_discussion_id, e.sub_discussion_id, t.task_number, t.title \
             FROM task_executions e \
             JOIN planning_tasks t ON t.id = e.task_id \
             WHERE e.id = ?1",
            [exec_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((parent, child, task_number, title)) = context else {
        return Ok(());
    };
    let Some(principal) = crate::db::discussions::get_discussion(conn, &parent)? else {
        return Ok(());
    };
    let reference = format!("KT-{task_number}");
    let lang = RoomLang::from_code(&principal.language);
    let child_link = child
        .as_deref()
        .map(|id| {
            format!(
                " {} `{id}`.",
                lang.pick(
                    "Sous-discussion :",
                    "Sub-discussion:",
                    "Subdiscusión:",
                    "子讨论："
                )
            )
        })
        .unwrap_or_default();
    let minutes = timeout_secs.map(|seconds| (seconds + 59) / 60);
    let since = minutes
        .map(|minutes| {
            lang.pick(
                format!(" depuis {minutes} min"),
                format!(" for {minutes} min"),
                format!(" desde hace {minutes} min"),
                format!("（已 {minutes} 分钟）"),
            )
        })
        .unwrap_or_default();
    let command = evidence.sentence(lang);
    let (label, body) = match kind {
        ExecutionTimeoutKind::Activity => (
            "activity_timeout",
            lang.pick(
                format!(
                    "Le worker n'a produit aucune activité (appel d'outil, message, commit ou \
                     livraison){since} : l'exécution est passée en `Interrupted` (origine `Working`), \
                     `resume_worker`.{command} Le worktree et la branche sont conservés. Décidez :\n\n\
                     1. **Reprendre le même worker** — `task_exec_resume` ;\n\
                     2. **Réaffecter à un autre worker** — `task_exec_reassign` ;\n\
                     3. **Reprendre la main** — `task_exec_reassign` vers votre propre session CLI."
                ),
                format!(
                    "The worker produced no activity (tool call, message, commit or \
                     delivery){since}: the execution moved to `Interrupted` (origin `Working`), \
                     `resume_worker`.{command} The worktree and the branch are kept. Decide:\n\n\
                     1. **Resume the same worker** — `task_exec_resume`;\n\
                     2. **Reassign to another worker** — `task_exec_reassign`;\n\
                     3. **Take over** — `task_exec_reassign` to your own CLI session."
                ),
                format!(
                    "El worker no produjo ninguna actividad (llamada a herramienta, mensaje, commit \
                     o entrega){since}: la ejecución pasó a `Interrupted` (origen `Working`), \
                     `resume_worker`.{command} El worktree y la rama se conservan. Decide:\n\n\
                     1. **Reanudar el mismo worker** — `task_exec_resume`;\n\
                     2. **Reasignar a otro worker** — `task_exec_reassign`;\n\
                     3. **Tomar el control** — `task_exec_reassign` hacia tu propia sesión CLI."
                ),
                format!(
                    "worker 没有产生任何活动（工具调用、消息、提交或交付）{since}：该执行已转为 \
                     `Interrupted`（来源 `Working`），`resume_worker`。{command}工作树和分支均已保留。请决定：\n\n\
                     1. **恢复同一个 worker** — `task_exec_resume`；\n\
                     2. **重新分配给另一个 worker** — `task_exec_reassign`；\n\
                     3. **接手** — 用 `task_exec_reassign` 转给您自己的 CLI 会话。"
                ),
            ),
        ),
        ExecutionTimeoutKind::ReviewWait => (
            "review_wait_timeout",
            lang.pick(
                format!(
                    "Une livraison attend votre revue{since} sans décision. Rien n'a été approuvé, rejeté \
                     ni annulé : l'exécution reste en `AwaitingReview`, la livraison, le worktree \
                     et la branche sont intacts. Relisez-la puis appelez `task_exec_review` \
                     (approuver ou demander des changements), ou `task_exec_reassign` / \
                     `task_exec_cancel` si le travail doit être repris."
                ),
                format!(
                    "A delivery has been waiting for your review{since} without a decision. \
                     Nothing was approved, rejected or cancelled: the execution stays in \
                     `AwaitingReview`, the delivery, the worktree and the branch are intact. Read \
                     it again then call `task_exec_review` (approve or request changes), or \
                     `task_exec_reassign` / `task_exec_cancel` if the work must be taken over."
                ),
                format!(
                    "Una entrega espera tu revisión{since} sin decisión. No se ha aprobado, \
                     rechazado ni cancelado nada: la ejecución sigue en `AwaitingReview`, la \
                     entrega, el worktree y la rama están intactos. Vuelve a leerla y luego llama \
                     a `task_exec_review` (aprobar o pedir cambios), o a `task_exec_reassign` / \
                     `task_exec_cancel` si hay que retomar el trabajo."
                ),
                format!(
                    "有一个交付正在等待您的审查{since}，尚无决定。没有任何内容被批准、拒绝或取消：\
                     该执行仍处于 `AwaitingReview`，交付、工作树和分支均完好。请重新阅读后调用 \
                     `task_exec_review`（批准或请求修改），如需接手该工作，可使用 \
                     `task_exec_reassign` / `task_exec_cancel`。"
                ),
            ),
        ),
        ExecutionTimeoutKind::TotalDuration => (
            "total_duration_timeout",
            lang.pick(
                "La durée totale impartie au run est dépassée alors qu'une livraison attend votre \
                 revue. Rien n'a été approuvé, rejeté ni annulé : l'exécution reste en \
                 `AwaitingReview`, la livraison, le worktree et la branche sont intacts. Relisez-la \
                 puis appelez `task_exec_review` (approuver ou demander des changements), ou \
                 `task_exec_reassign` / `task_exec_cancel` si le travail doit être repris.",
                "The total duration allotted to the run is exceeded while a delivery is waiting \
                 for your review. Nothing was approved, rejected or cancelled: the execution stays \
                 in `AwaitingReview`, the delivery, the worktree and the branch are intact. Read it \
                 again then call `task_exec_review` (approve or request changes), or \
                 `task_exec_reassign` / `task_exec_cancel` if the work must be taken over.",
                "Se superó la duración total asignada a la ejecución mientras una entrega espera \
                 tu revisión. No se ha aprobado, rechazado ni cancelado nada: la ejecución sigue \
                 en `AwaitingReview`, la entrega, el worktree y la rama están intactos. Vuelve a \
                 leerla y luego llama a `task_exec_review` (aprobar o pedir cambios), o a \
                 `task_exec_reassign` / `task_exec_cancel` si hay que retomar el trabajo.",
                "运行的总时长已超出，而一个交付仍在等待您的审查。没有任何内容被批准、拒绝或取消：\
                 该执行仍处于 `AwaitingReview`，交付、工作树和分支均完好。请重新阅读后调用 \
                 `task_exec_review`（批准或请求修改），如需接手该工作，可使用 \
                 `task_exec_reassign` / `task_exec_cancel`。",
            )
            .to_string(),
        ),
        ExecutionTimeoutKind::QueueWait => {
            let (reason, position) = queue_wait_state(conn, exec_id)?;
            let reason = reason.unwrap_or_else(|| "concurrency_limit_or_scheduler".to_string());
            let position = position
                .map(|position| format!("#{position}"))
                .unwrap_or_else(|| "n/a".to_string());
            (
                "queue_wait_timeout",
                lang.pick(
format!(
                        "L'exécution attend son tour de worker{since} (raison : `{reason}`, \
                         position : {position}). Ce n'est pas un silence : rien n'est interrompu, \
                         l'exécution reste `Working` et démarrera dès qu'un créneau se libère. \
                         Décidez :\n\n\
                         1. **Attendre** — rien à faire ;\n\
                         2. **Libérer un créneau** — terminez ou annulez une autre exécution ;\n\
                         3. **Reprendre la main** — `task_exec_reassign` vers votre propre session CLI."
                    ),
format!(
                        "The execution has been waiting for its worker's turn{since} (reason: \
                         `{reason}`, position: {position}). This is not silence: nothing is \
                         interrupted, the execution stays `Working` and starts as soon as a slot \
                         frees up. Decide:\n\n\
                         1. **Keep waiting** — nothing to do;\n\
                         2. **Free a slot** — finish or cancel another execution;\n\
                         3. **Take over** — `task_exec_reassign` to your own CLI session."
                    ),
format!(
                        "La ejecución espera su turno de worker{since} (motivo: `{reason}`, \
                         posición: {position}). No es un silencio: nada se interrumpe, la \
                         ejecución sigue en `Working` y empezará en cuanto se libere un hueco. \
                         Decide:\n\n\
                         1. **Esperar** — nada que hacer;\n\
                         2. **Liberar un hueco** — termina o cancela otra ejecución;\n\
                         3. **Tomar el control** — `task_exec_reassign` hacia tu propia sesión CLI."
                    ),
format!(
                        "该执行正在等待 worker 的轮次{since}（原因：`{reason}`，位置：{position}）。\
                         这不是静默：没有任何中断，执行保持 `Working`，一旦有空位就会启动。\
                         请决定：\n\n\
                         1. **继续等待** — 无需操作；\n\
                         2. **腾出空位** — 完成或取消另一个执行；\n\
                         3. **接手** — 用 `task_exec_reassign` 转给您自己的 CLI 会话。"
                    ),
),
            )
        }
        _ => return Ok(()),
    };
    let message = DiscussionMessage {
        id: format!(
            "orch-principal-timeout:{exec_id}:{label}:{}",
            Uuid::new_v4()
        ),
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content: lang.pick(
            format!(
                "**Événement d'orchestration — {reference}**\n\n\
                 L'exécution `{exec_id}` (**{title}**) demande une décision.{child_link} {body}"
            ),
            format!(
                "**Orchestration event — {reference}**\n\n\
                 Execution `{exec_id}` (**{title}**) needs a decision.{child_link} {body}"
            ),
            format!(
                "**Evento de orquestación — {reference}**\n\n\
                 La ejecución `{exec_id}` (**{title}**) necesita una decisión.{child_link} {body}"
            ),
            format!(
                "**编排事件 — {reference}**\n\n\
                 执行 `{exec_id}`（**{title}**）需要一项决定。{child_link} {body}"
            ),
        ),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: crate::models::MessageKind::Orchestration,
    };
    let targets = [principal_notice_target(conn, exec_id, principal.agent)?];
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        conn,
        &parent,
        &message,
        &targets,
        &[],
        None,
    )?;
    Ok(())
}

/// KT-2229 — what the process table said of a silent worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SilenceEvidence {
    /// No command of its own was running.
    NoCommand,
    /// One was, past the bound of a tool in flight.
    CommandHung,
    /// Its processes could not be told apart on this system.
    Unverified,
}

impl SilenceEvidence {
    fn sentence(self, lang: RoomLang) -> &'static str {
        match self {
            Self::NoCommand => lang.pick(
                " Aucune commande lancée par ce worker ne tournait non plus.",
                " No command started by this worker was running either.",
                " Tampoco había ningún comando de este worker en marcha.",
                "该 worker 启动的命令也没有在运行。",
            ),
            Self::CommandHung => lang.pick(
                " Une commande de ce worker tournait encore, mais au-delà de la durée maximale d'un outil sans aucun signe.",
                " A command of this worker was still running, but past the longest time a tool may stay without a sign.",
                " Un comando de este worker seguía en marcha, pero más allá del tiempo máximo de una herramienta sin ninguna señal.",
                "该 worker 的一个命令仍在运行，但已超过工具无任何信号的最长时间。",
            ),
            Self::Unverified => lang.pick(
                " Kronn n'a pas pu vérifier si une commande de ce worker tournait encore.",
                " Kronn could not check whether a command of this worker was still running.",
                " Kronn no pudo comprobar si un comando de este worker seguía en marcha.",
                "Kronn 无法确认该 worker 的命令是否仍在运行。",
            ),
        }
    }
}

pub fn apply_execution_timeout(
    conn: &Connection,
    exec_id: &str,
    kind: ExecutionTimeoutKind,
) -> Result<bool> {
    apply_execution_timeout_with(conn, exec_id, kind, SilenceEvidence::Unverified)
}

pub fn apply_execution_timeout_with(
    conn: &Connection,
    exec_id: &str,
    kind: ExecutionTimeoutKind,
    evidence: SilenceEvidence,
) -> Result<bool> {
    in_savepoint(conn, |conn| {
        let execution = get_task_execution(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("unknown task execution"))?;
        if execution.status.is_terminal() {
            return Ok(false);
        }
        let label = match kind {
            ExecutionTimeoutKind::Activity => "activity_timeout",
            ExecutionTimeoutKind::TotalDuration => "total_duration_timeout",
            ExecutionTimeoutKind::ReviewWait => "review_wait_timeout",
            ExecutionTimeoutKind::HumanWait => "human_wait_timeout",
            ExecutionTimeoutKind::QueueWait => "queue_wait_timeout",
        };
        if kind == ExecutionTimeoutKind::QueueWait {
            // KT-1689 — the principal is told once per dispatch, and nothing
            // moves: the execution stays `Working`, its dispatch stays queued.
            let Some(dispatch_id) = execution.dispatch_job_id.clone() else {
                return Ok(false);
            };
            let still_queued =
                crate::db::agent_dispatch::get(conn, &dispatch_id)?.is_some_and(|job| {
                    job.status == crate::db::agent_dispatch::DispatchStatus::Pending
                });
            if execution.status != TaskExecutionStatus::Working
                || !still_queued
                || queue_wait_reported(conn, exec_id, &dispatch_id)?
            {
                return Ok(false);
            }
            record_reconciliation_event(
                conn,
                "execution",
                exec_id,
                label,
                serde_json::json!({ "dispatch_id": dispatch_id }),
            )?;
            notify_principal_of_timeout(
                conn,
                exec_id,
                kind,
                Some(i64::from(default_queue_timeout_secs())),
                evidence,
            )?;
            return Ok(true);
        }
        if kind == ExecutionTimeoutKind::Activity {
            // KT-1247 — a silent worker is handed back, never discarded. The
            // clock only means something while the attempt is `Working`: a
            // delivery that already moved the row on (`AwaitingReview`) or a
            // parked row owes no activity, so the stale deadline is disarmed
            // and nothing is interrupted.
            if execution.status != TaskExecutionStatus::Working {
                conn.execute(
                    "UPDATE task_execution_recovery SET activity_deadline_at = NULL, \
                            updated_at = ?2 WHERE task_execution_id = ?1",
                    params![exec_id, Utc::now().to_rfc3339()],
                )?;
                return Ok(false);
            }
            // KT-1689 — a dispatch still waiting for its turn is not silence,
            // whatever the scan saw: the clock starts when the worker does.
            if let Some(dispatch_id) = execution.dispatch_job_id.as_deref() {
                let queued =
                    crate::db::agent_dispatch::get(conn, dispatch_id)?.is_some_and(|job| {
                        job.status == crate::db::agent_dispatch::DispatchStatus::Pending
                    });
                if queued {
                    return Ok(false);
                }
            }
            // Activity may have landed between the scan and this apply.
            let pushed: Option<String> = conn
                .query_row(
                    "SELECT activity_deadline_at FROM task_execution_recovery \
                     WHERE task_execution_id = ?1",
                    [exec_id],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            if pushed.is_some_and(|value| parse_dt(value) > Utc::now()) {
                return Ok(false);
            }
            let policy_secs = get_resilience_policy(conn, &execution.orchestration_run_id)?
                .activity_timeout_secs
                .map(i64::from);
            let timeout_secs = effective_activity_secs(policy_secs, TaskExecutionStatus::Working);
            // The provider run is settled with the execution so the later
            // resume enqueues a fresh dispatch instead of mistaking a dead
            // Running row for a live worker.
            if let Some(dispatch_id) = execution.dispatch_job_id.as_deref() {
                crate::db::agent_dispatch::mark_failed_with_kind(
                    conn,
                    dispatch_id,
                    "activity_timeout: no worker activity before the deadline",
                    "dispatch_stalled",
                )?;
            }
            record_reconciliation_event(
                conn,
                "execution",
                exec_id,
                label,
                serde_json::json!({ "status": execution.status.as_str() }),
            )?;
            transition_execution(
                conn,
                exec_id,
                TaskExecutionStatus::Interrupted,
                &OrchestrationActor {
                    kind: PlanningActorKind::System,
                    id: Some("orchestration-watchdog".into()),
                    session_id: None,
                    source_message_id: None,
                    token_declared: false,
                },
                serde_json::json!({ "timeout_kind": label }),
            )?;
            conn.execute(
                "UPDATE task_execution_recovery SET activity_deadline_at = NULL, \
                        review_deadline_at = NULL, human_wait_started_at = NULL, \
                        recovery_action = 'resume_worker', recovery_reason = ?2, \
                        pending = 1, updated_at = ?3 \
                 WHERE task_execution_id = ?1",
                params![exec_id, label, Utc::now().to_rfc3339()],
            )?;
            notify_principal_of_timeout(conn, exec_id, kind, timeout_secs, evidence)?;
            return Ok(true);
        }
        let delivered = execution.status == TaskExecutionStatus::AwaitingReview;
        if kind == ExecutionTimeoutKind::ReviewWait
            || (kind == ExecutionTimeoutKind::TotalDuration && delivered)
        {
            // KT-1293 — the delivery is untouched and no review is written: the
            // principal is alerted, and only the principal decides. The row
            // therefore stays `AwaitingReview`, the one state `task_exec_review`
            // accepts, so the alert's own advice (approve / request changes) is
            // still honoured. Escalating here locked the principal out of the
            // review. The total-duration clock takes the same road for a
            // delivered attempt; the review clock only means something while a
            // delivery waits.
            if !delivered {
                conn.execute(
                    "UPDATE task_execution_recovery SET review_deadline_at = NULL, \
                            updated_at = ?2 WHERE task_execution_id = ?1",
                    params![exec_id, Utc::now().to_rfc3339()],
                )?;
                return Ok(false);
            }
            record_reconciliation_event(
                conn,
                "execution",
                exec_id,
                label,
                serde_json::json!({ "status": execution.status.as_str() }),
            )?;
            // Disarming the review deadline makes the alert fire once; the
            // total-duration clock is dropped like on every human wait.
            conn.execute(
                "UPDATE task_execution_recovery SET activity_deadline_at = NULL, \
                        review_deadline_at = NULL, total_deadline_at = NULL, \
                        human_wait_started_at = NULL, recovery_action = 'await_review', \
                        recovery_reason = ?2, pending = 0, updated_at = ?3 \
                 WHERE task_execution_id = ?1",
                params![exec_id, label, Utc::now().to_rfc3339()],
            )?;
            let waited_secs = if kind == ExecutionTimeoutKind::ReviewWait {
                let policy_secs = get_resilience_policy(conn, &execution.orchestration_run_id)?
                    .review_timeout_secs
                    .map(i64::from);
                Some(effective_review_secs(policy_secs))
            } else {
                None
            };
            notify_principal_of_timeout(conn, exec_id, kind, waited_secs, evidence)?;
            return Ok(true);
        }
        record_reconciliation_event(
            conn,
            "execution",
            exec_id,
            label,
            serde_json::json!({ "status": execution.status.as_str() }),
        )?;
        if execution.status != TaskExecutionStatus::Escalated {
            transition_execution(
                conn,
                exec_id,
                TaskExecutionStatus::Escalated,
                &OrchestrationActor {
                    kind: PlanningActorKind::System,
                    id: Some("orchestration-watchdog".into()),
                    session_id: None,
                    source_message_id: None,
                    token_declared: false,
                },
                serde_json::json!({ "timeout_kind": label }),
            )?;
        }
        conn.execute(
            "UPDATE task_execution_recovery SET activity_deadline_at = NULL, \
                    review_deadline_at = NULL, total_deadline_at = NULL, \
                    human_wait_started_at = NULL, recovery_action = 'await_human', \
                    recovery_reason = ?2, pending = 0, updated_at = ?3 \
             WHERE task_execution_id = ?1",
            params![exec_id, label, Utc::now().to_rfc3339()],
        )?;
        Ok(true)
    })
}

pub fn record_reconciliation_event(
    conn: &Connection,
    subject_kind: &str,
    subject_id: &str,
    action: &str,
    details: serde_json::Value,
) -> Result<()> {
    conn.execute(
        "INSERT INTO orchestration_reconciliation_events \
         (id, subject_kind, subject_id, action, details_json, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            Uuid::new_v4().to_string(),
            subject_kind,
            subject_id,
            action,
            serde_json::to_string(&details)?,
            Utc::now().to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn clear_execution_recovery(conn: &Connection, exec_id: &str, applied: &str) -> Result<()> {
    record_reconciliation_event(
        conn,
        "execution",
        exec_id,
        "recovery_applied",
        serde_json::json!({ "action": applied }),
    )?;
    conn.execute(
        "UPDATE task_execution_recovery SET pending = 0, updated_at = ?2 \
         WHERE task_execution_id = ?1",
        params![exec_id, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

/// KT-1537 — consume the decision a `/resume` has just applied, and only that
/// one.
///
/// The resume moves the execution on (e.g. `Interrupted -> Working`) and only
/// then consumes the decision, in a separate write. A worker whose woken
/// dispatch ends at once is parked `Interrupted` with a fresh pending decision
/// by [`interrupt_undelivered_execution_for_dispatch`] before that second
/// write; consuming then wiped the NEW decision, leaving an `Interrupted`
/// execution that `/resume` refused (« already consumed ») and that could not
/// deliver (it is not `Working`).
///
/// Two guards, both inside one savepoint. An `Interrupted` execution carries a
/// decision the resume did not apply (a successful resume never leaves it
/// there), so it stays pending. And the write is keyed on the identity of the
/// applied decision (action, reason, assignment generation): a reassignment
/// that re-arms the row inside the resume window changes it, and is not wiped
/// even though the execution never became `Interrupted`. `updated_at` is not a
/// usable key, every state transition touches it. Returns whether the applied
/// decision was consumed.
pub fn consume_applied_recovery(
    conn: &Connection,
    exec_id: &str,
    applied: &TaskExecutionRecovery,
) -> Result<bool> {
    in_savepoint(conn, |conn| {
        let interrupted_again = get_task_execution(conn, exec_id)?
            .is_some_and(|execution| execution.status == TaskExecutionStatus::Interrupted);
        if interrupted_again {
            return Ok(false);
        }
        let consumed = conn.execute(
            "UPDATE task_execution_recovery SET pending = 0, updated_at = ?5 \
             WHERE task_execution_id = ?1 AND recovery_action = ?2 \
               AND recovery_reason = ?3 AND assignment_generation = ?4",
            params![
                exec_id,
                applied.recovery_action.as_str(),
                applied.recovery_reason,
                i64::from(applied.assignment_generation),
                Utc::now().to_rfc3339(),
            ],
        )?;
        if consumed == 0 {
            return Ok(false);
        }
        record_reconciliation_event(
            conn,
            "execution",
            exec_id,
            "recovery_applied",
            serde_json::json!({ "action": applied.recovery_action.as_str() }),
        )?;
        Ok(true)
    })
}

/// KT-1537 — arm again the consumed decision of an `Interrupted` execution, but
/// only when it is an undelivered `resume_worker`.
///
/// An interruption is a new event: the decision a previous resume consumed does
/// not answer it, and most decisions describe a state that may have moved (the
/// Git target, the child room, the worktree, the CLI). Only the worker that
/// ended without a delivery has nothing to re-read: its parked decision is
/// « wake this same worker once », which `wake_recovered_worker` checks itself.
/// It is made pending again as is. Every other case (no row, another action,
/// another origin) returns `false` and the caller re-derives the decision. A
/// pending decision is never touched, and a non-`Interrupted` execution (the
/// replay of a resume that already moved it on, or a cancelled one) is never
/// re-armed: that stays the double-resume guard.
pub fn rearm_consumed_recovery(conn: &Connection, exec_id: &str) -> Result<bool> {
    in_savepoint(conn, |conn| {
        let Some(execution) = get_task_execution(conn, exec_id)? else {
            return Ok(false);
        };
        let Some(origin) = execution
            .interrupted_from_status
            .filter(|_| execution.status == TaskExecutionStatus::Interrupted)
        else {
            return Ok(false);
        };
        let Some(recovery) = get_execution_recovery(conn, exec_id)? else {
            return Ok(false);
        };
        if recovery.pending
            || recovery.recovery_action != ExecutionRecoveryAction::ResumeWorker
            || !is_undelivered_worker_reason(&recovery.recovery_reason)
            || !recovery.recovery_action.resumable_from(origin)
        {
            return Ok(false);
        }
        record_reconciliation_event(
            conn,
            "execution",
            exec_id,
            "recovery_rearmed",
            serde_json::json!({ "action": recovery.recovery_action.as_str() }),
        )?;
        conn.execute(
            "UPDATE task_execution_recovery SET pending = 1, updated_at = ?2 \
             WHERE task_execution_id = ?1",
            params![exec_id, Utc::now().to_rfc3339()],
        )?;
        Ok(true)
    })
}

/// Whether `task_exec_reassign` takes an execution escalated by `action`; the
/// others park an infrastructure or integration checkpoint to repair first.
pub fn escalation_is_reassignable(action: ExecutionRecoveryAction) -> bool {
    matches!(
        action,
        ExecutionRecoveryAction::ResumeWorker
            | ExecutionRecoveryAction::AwaitReview
            | ExecutionRecoveryAction::AwaitHuman
            | ExecutionRecoveryAction::BlockAgentUnavailable
    )
}

/// KT-1708 — whether an escalation only parks a worker that ended without
/// delivering: a restart turns its waiting `resume_worker` into this gate.
pub fn escalation_parks_undelivered_worker(recovery: &TaskExecutionRecovery) -> bool {
    matches!(
        recovery.recovery_action,
        ExecutionRecoveryAction::AwaitHuman | ExecutionRecoveryAction::ResumeWorker
    ) && is_undelivered_worker_reason(&recovery.recovery_reason)
}

/// KT-1708 — what `/resume` does with an `Escalated` execution.
#[derive(Debug, Clone)]
pub enum EscalatedResume {
    /// The escalation parked an undelivered worker: its decision is armed again
    /// as « wake this same worker once », in its worktree.
    WakeWorker(TaskExecutionRecovery),
    /// Any other escalation: `/resume` does not apply to it.
    Refused {
        recovery: Option<TaskExecutionRecovery>,
        reassignable: bool,
        /// The parked worker ended without delivering twice in a row: the
        /// status advises a reassignment, and `/resume` follows it.
        ended_twice: bool,
    },
}

/// KT-1708 — the `Escalated` counterpart of [`rearm_consumed_recovery`]: the
/// escalation of an undelivered worker gets a pending `resume_worker` back,
/// whether its decision was consumed or not, unless it ended twice in a row;
/// every other one is refused with whether a reassignment takes it. A refusal
/// writes nothing.
pub fn rearm_escalated_worker(conn: &Connection, exec_id: &str) -> Result<EscalatedResume> {
    in_savepoint(conn, |conn| {
        let execution = get_task_execution(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("task execution not found"))?;
        if execution.status != TaskExecutionStatus::Escalated {
            bail!("execution is {}, not Escalated", execution.status.as_str());
        }
        let recovery = get_execution_recovery(conn, exec_id)?;
        let Some(parked) = recovery
            .as_ref()
            .filter(|recovery| escalation_parks_undelivered_worker(recovery))
        else {
            let reassignable = recovery
                .as_ref()
                .is_none_or(|recovery| escalation_is_reassignable(recovery.recovery_action));
            return Ok(EscalatedResume::Refused {
                recovery,
                reassignable,
                ended_twice: false,
            });
        };
        if undelivered_ends_in_a_row(conn, exec_id)? >= 2 {
            return Ok(EscalatedResume::Refused {
                recovery: Some(parked.clone()),
                reassignable: true,
                ended_twice: true,
            });
        }
        record_reconciliation_event(
            conn,
            "execution",
            exec_id,
            "recovery_rearmed",
            serde_json::json!({
                "action": ExecutionRecoveryAction::ResumeWorker.as_str(),
                "escalated_by": parked.recovery_action.as_str(),
            }),
        )?;
        conn.execute(
            "UPDATE task_execution_recovery SET recovery_action = 'resume_worker', \
                    pending = 1, updated_at = ?2 \
             WHERE task_execution_id = ?1",
            params![exec_id, Utc::now().to_rfc3339()],
        )?;
        let rearmed = get_execution_recovery(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("the re-armed decision vanished"))?;
        Ok(EscalatedResume::WakeWorker(rearmed))
    })
}

/// Rebuild an integration candidate against an observed real target tip, from an
/// interrupted row or from an `Applying` one whose target advanced. The origin
/// guard is honoured, and all stale candidate/apply checkpoints are cleared
/// atomically before Git runs.
pub fn resume_rebuild_candidate(
    conn: &Connection,
    exec_id: &str,
    target_sha: &str,
    cause: &str,
    actor: &OrchestrationActor,
) -> Result<bool> {
    in_savepoint(conn, |conn| {
        if !transition_execution(
            conn,
            exec_id,
            TaskExecutionStatus::Integrating,
            actor,
            serde_json::json!({ "recovery": cause, "target_sha": target_sha }),
        )? {
            return Ok(false);
        }
        conn.execute(
            "UPDATE task_executions SET candidate_target_sha = ?2, \
                    candidate_merge_sha = NULL, integrated_sha = NULL, backup_ref = NULL, \
                    updated_at = ?3 WHERE id = ?1",
            params![exec_id, target_sha, Utc::now().to_rfc3339()],
        )?;
        record_execution_event(
            conn,
            exec_id,
            "integration_reanchored",
            Some(TaskExecutionStatus::Integrating),
            Some(TaskExecutionStatus::Integrating),
            actor,
            serde_json::json!({ "target_sha": target_sha }),
        )?;
        Ok(true)
    })
}

/// Replace only the worker coordinates. The sub-discussion, workspace,
/// deliveries, review history and every Git SHA remain untouched.
fn restore_reassigned_cli_worker_to_origin(
    conn: &Connection,
    execution: &TaskExecution,
) -> Result<()> {
    let Some(session_pk) = execution.worker_cli_session_id else {
        bail!("CLI reassignment has no exact session identity");
    };
    let Some(child) = execution.sub_discussion_id.as_deref() else {
        bail!("CLI reassignment has no child discussion");
    };
    if child == execution.parent_discussion_id {
        return Ok(());
    }
    crate::db::cli_worker_bindings::return_to_origin(
        conn,
        &execution.id,
        session_pk,
        execution.worker_agent_type.as_deref(),
        &execution.parent_discussion_id,
        child,
    )
    .map(|_| ())
}

pub fn reassign_execution_worker(
    conn: &Connection,
    exec_id: &str,
    selection: &CampaignWorkerSelection,
    reason: &str,
    actor: &OrchestrationActor,
) -> Result<TaskExecution> {
    reassign_execution_worker_keeping_origin(conn, exec_id, selection, reason, actor, false)
}

/// [`reassign_execution_worker`] that can leave the worker a quota fallback
/// remembered in place (KT-1564). A new assignment normally ends that memory;
/// only a move that is not yet back on the original provider keeps it, so a
/// fallback provider's own retry never erases where the execution must return.
pub fn reassign_execution_worker_keeping_origin(
    conn: &Connection,
    exec_id: &str,
    selection: &CampaignWorkerSelection,
    reason: &str,
    actor: &OrchestrationActor,
    keep_quota_origin: bool,
) -> Result<TaskExecution> {
    check_stored_model("worker", selection.model.as_deref())?;
    in_savepoint(conn, |conn| {
        let mut execution = get_task_execution(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("unknown task execution"))?;
        // KT-1646 — a checkout a release is removing is not handed to a worker.
        crate::core::checkout_release::ensure_not_being_released(exec_id)?;
        if execution.status.is_terminal() {
            bail!("a terminal execution cannot be reassigned");
        }
        if crate::agents::runner::is_http_chat_agent(&selection.target.agent_type)
            && awaiting_git_worker(conn, &execution)?
        {
            bail!("merge conflict requires a worker with Git shell access");
        }
        // KT-1345 — a reassignment schedules another worker attempt: the campaign's token
        // budget stays authoritative over it.
        if let Some(stop) = execution_token_budget_stop(conn, exec_id)? {
            bail!(
                "{TOKEN_BUDGET_EXHAUSTED}: the campaign consumed {} of its {} token budget, so \
                 no further worker attempt is scheduled",
                stop.used,
                stop.budget
            );
        }
        if execution.status == TaskExecutionStatus::Escalated {
            let recovery = get_execution_recovery(conn, exec_id)?;
            let structurally_reassignable = recovery
                .as_ref()
                .is_none_or(|recovery| escalation_is_reassignable(recovery.recovery_action));
            if !structurally_reassignable {
                let action = recovery
                    .as_ref()
                    .map(|recovery| recovery.recovery_action.as_str())
                    .unwrap_or("unknown");
                bail!(
                    "execution {exec_id} is Escalated by recovery action `{action}`; repair that \
                     infrastructure/integration checkpoint before reassigning a worker"
                );
            }
        }
        // KT-791 — reassigning rejects the pending delivery: its manifest stays in
        // the attempt history and the replacement works on the next attempt.
        if execution.status == TaskExecutionStatus::AwaitingReview {
            if !transition_execution(
                conn,
                exec_id,
                TaskExecutionStatus::ChangesRequested,
                actor,
                serde_json::json!({
                    "phase": "reassignment",
                    "delivery": "rejected",
                    "attempt": execution.attempt_no,
                    "reason": reason,
                }),
            )? {
                bail!("execution {exec_id} raced out of AwaitingReview");
            }
            execution = get_task_execution(conn, exec_id)?
                .ok_or_else(|| anyhow::anyhow!("execution vanished rejecting its delivery"))?;
        }
        let resumable_worker_state = matches!(
            execution.status,
            TaskExecutionStatus::Working
                | TaskExecutionStatus::ChangesRequested
                | TaskExecutionStatus::Escalated
        ) || (execution.status == TaskExecutionStatus::Interrupted
            && matches!(
                execution.interrupted_from_status,
                Some(TaskExecutionStatus::Working | TaskExecutionStatus::ChangesRequested)
            ))
            // KT-640: a live CLI control offer awaiting the exact target
            // session's acceptance is the ONE `Blocked` hold a principal may
            // redirect — the worker never started, so nothing but the offer
            // itself needs unwinding. Every other `Blocked` reason (a session
            // conflict needing a human pick, or an Applying-origin infra/dirty
            // -main hold) stays refused by the fallthrough below.
            || (execution.status == TaskExecutionStatus::Blocked
                && execution.blocked_reason_code
                    == Some(BlockedReasonCode::AwaitingWorkerAcceptance));
        if !resumable_worker_state {
            bail!(
                "execution {} is {}, not a resumable worker state",
                exec_id,
                execution.status.as_str()
            );
        }
        // KT-1402 — the replacement worker is briefed on the task's current DoD,
        // and its deliveries are judged against the snapshot: re-adopt it here,
        // or an execution whose DoD was edited after launch refuses every
        // delivery of the new worker as well.
        if let Some(task) = crate::db::planning::get_task(conn, &execution.task_id)? {
            let dod_ids = task
                .definition_of_done
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>();
            if readopt_dod_snapshot(conn, exec_id, &dod_ids, false, "worker_reassigned", actor)? {
                execution.worker_dod_ids = Some(dod_ids);
            }
        }
        // KT-640: clear the awaiting-acceptance hold back to its Provisioning
        // origin (ADR §3 checkpoint guard — `Blocked` resumes ONLY to
        // `blocked_from_status`) BEFORE this reassignment proceeds. This also
        // clears `blocked_reason{,_code}`/`blocked_from_status` on the row, so
        // even a caller that skipped the offer cancellation below could never
        // read this execution as still awaiting the superseded worker. The
        // caller (native dispatch or a fresh CLI offer) drives Provisioning to
        // its next state exactly like the initial KT-328 handshake.
        if execution.status == TaskExecutionStatus::Blocked {
            if !transition_execution(
                conn,
                exec_id,
                TaskExecutionStatus::Provisioning,
                actor,
                serde_json::json!({ "phase": "reassignment", "reason": reason }),
            )? {
                bail!("execution {exec_id} raced out of its awaiting-acceptance hold");
            }
            execution = get_task_execution(conn, exec_id)?
                .ok_or_else(|| anyhow::anyhow!("execution vanished resuming its Blocked hold"))?;
        }
        // A lease marked settled proves its supervised Git operation already
        // returned. Reap it before deciding whether a live commit still bars
        // reassignment; this recovers a transient DELETE failure without ever
        // crossing a running Git boundary.
        conn.execute(
            "DELETE FROM task_execution_commit_leases \
              WHERE task_execution_id = ?1 AND settled_at IS NOT NULL",
            [exec_id],
        )?;
        let commit_in_progress: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_execution_commit_leases \
              WHERE task_execution_id = ?1)",
            [exec_id],
            |row| row.get(0),
        )?;
        if commit_in_progress {
            bail!("execution {exec_id} has a worker commit in progress; retry reassignment after it settles");
        }
        let run = get_orchestration_run(conn, &execution.orchestration_run_id)?
            .ok_or_else(|| anyhow::anyhow!("orchestration run vanished"))?;
        let mut selection_run = run.clone();
        // The already-assigned CLI may still own its accepted child room.
        // Only that exact assignment may be recovered there; a replacement
        // remains subject to the ordinary principal-room selection contract.
        if execution.worker_target_kind == Some(MessageTargetKind::Cli)
            && selection.target.kind == MessageTargetKind::Cli
            && execution.worker_cli_session_id == selection.target.cli_session_id
            && execution.worker_agent_type.as_deref()
                == Some(agent_type_to_db(&selection.target.agent_type).as_str())
        {
            if let Some(child) = execution.sub_discussion_id.as_deref() {
                let owns_child: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM discussion_sessions s \
                     JOIN discussions d ON d.id = s.disc_id \
                     WHERE s.id = ?1 AND s.disc_id = ?2 AND s.status <> 'left' \
                       AND d.archived = 0)",
                    params![execution.worker_cli_session_id, child],
                    |row| row.get(0),
                )?;
                if owns_child {
                    selection_run.discussion_id = child.to_string();
                }
            }
        }
        resolve_campaign_worker(conn, &selection_run, Some(selection))?;
        if execution.worker_target_kind == Some(MessageTargetKind::Cli)
            && (selection.target.kind != MessageTargetKind::Cli
                || execution.worker_cli_session_id != selection.target.cli_session_id)
        {
            restore_reassigned_cli_worker_to_origin(conn, &execution)?;
        }
        if let Some(dispatch_id) = execution.dispatch_job_id.as_deref() {
            crate::db::agent_dispatch::cancel_for_discussion_by_id(
                conn,
                execution.sub_discussion_id.as_deref().unwrap_or(""),
                dispatch_id,
            )?;
        }
        // A CLI-owned room cannot have an authorized native obligation. Retire
        // any legacy pending jobs before changing that owner, or the explicit
        // switch to native would make old parasitic work runnable again.
        if execution.worker_target_kind == Some(MessageTargetKind::Cli)
            || selection.target.kind == MessageTargetKind::Cli
        {
            if let Some(child) = execution.sub_discussion_id.as_deref() {
                crate::db::agent_dispatch::cancel_pending_for_discussion(conn, child)?;
            }
        }
        crate::db::worker_offers::cancel_live_offers_for_execution(conn, exec_id)?;
        let now = Utc::now().to_rfc3339();
        // Repair historical rework rows that still point at an already-reviewed attempt.
        // Pre-KT-385 request_changes forgot to advance it; pre-KT-497 validation/integration
        // send-backs did the same after an approve. In both cases attempt N already owns its
        // delivery/review/message audit identities, so the next delivery must use N+1.
        // Correct rows already point at an unreviewed attempt, making this idempotent.
        // KT-648: a DELIVERY is enough. An escalation that never produced a review —
        // a review-wait or total timeout, or a worker that became unavailable —
        // leaves the attempt reviewless while it already owns its message identities.
        // An explicit replacement starts a full attempt. A restart of the
        // same assignment keeps the pin to the SHA checked by the principal.
        let was_verification = crate::db::worker_reviews::checked_head(conn, &execution)?.is_some();
        let repaired_rework_attempt = was_verification
            || crate::db::worker_reviews::get_review(conn, exec_id, execution.attempt_no)?
                .is_some()
            || crate::db::worker_deliveries::get_delivery(conn, exec_id, execution.attempt_no)?
                .is_some();
        if repaired_rework_attempt {
            conn.execute(
                "UPDATE task_executions SET attempt_no = attempt_no + 1, updated_at = ?2 \
                 WHERE id = ?1",
                params![exec_id, now],
            )?;
            record_execution_event(
                conn,
                exec_id,
                "rework_attempt_repaired",
                Some(execution.status),
                Some(execution.status),
                actor,
                serde_json::json!({
                    "from_attempt": execution.attempt_no,
                    "to_attempt": execution.attempt_no + 1,
                    "reason": if was_verification { "verification_reassigned" } else { "reviewed_attempt_was_not_advanced" },
                }),
            )?;
        }
        conn.execute(
            "INSERT INTO task_execution_recovery (\
                 task_execution_id, recovery_action, recovery_reason, last_activity_at, \
                 assignment_generation, updated_at\
             ) VALUES (?1, 'resume_worker', ?2, ?3, 1, ?3) \
             ON CONFLICT(task_execution_id) DO UPDATE SET \
                 recovery_action = 'resume_worker', recovery_reason = excluded.recovery_reason, \
                 assignment_generation = assignment_generation + 1, pending = 1, \
                 updated_at = excluded.updated_at",
            params![exec_id, reason, now],
        )?;
        let generation: i64 = conn.query_row(
            "SELECT assignment_generation FROM task_execution_recovery WHERE task_execution_id = ?1",
            [exec_id],
            |row| row.get(0),
        )?;
        conn.execute(
            "UPDATE task_executions SET worker_target_kind = ?2, worker_cli_session_id = ?3, \
                    worker_agent_type = ?4, worker_model = ?5, worker_model_tier = ?6, \
                    worker_profile_id = ?7, dispatch_job_id = NULL, updated_at = ?8, \
                    worker_connection_id = ?9, worker_served_model = NULL \
             WHERE id = ?1",
            params![
                exec_id,
                target_kind_to_db(Some(selection.target.kind)),
                selection.target.cli_session_id,
                agent_type_to_db(&selection.target.agent_type),
                selection.model,
                selection.target.tier.as_ref().map(model_tier_to_db),
                selection.profile_id,
                now,
                selection.target.connection_id,
            ],
        )?;
        if execution.worker_target_kind == Some(MessageTargetKind::Cli)
            && selection.target.kind != MessageTargetKind::Cli
        {
            if let Some(child) = execution.sub_discussion_id.as_deref() {
                // This guarded, audited reassignment explicitly authorizes a
                // native worker. Release any earlier CLI containment in the
                // same savepoint, never via an unrelated room toggle.
                conn.execute(
                    "UPDATE discussions SET no_agent = 0, updated_at = ?2 WHERE id = ?1",
                    params![child, now],
                )?;
            }
        }
        conn.execute(
            "INSERT INTO task_execution_assignment_events (\
                 id, task_execution_id, generation, worker_target_kind, worker_cli_session_id, \
                 worker_agent_type, worker_model, worker_model_tier, worker_profile_id, reason, \
                 actor_kind, actor_id, source_message_id, created_at\
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
            params![
                Uuid::new_v4().to_string(),
                exec_id,
                generation,
                target_kind_to_db(Some(selection.target.kind)),
                selection.target.cli_session_id,
                agent_type_to_db(&selection.target.agent_type),
                selection.model,
                selection.target.tier.as_ref().map(model_tier_to_db),
                selection.profile_id,
                reason,
                actor.kind.as_str(),
                actor.id,
                actor.source_message_id,
                now,
            ],
        )?;
        record_execution_event(
            conn,
            exec_id,
            "worker_reassigned",
            Some(execution.status),
            Some(execution.status),
            actor,
            serde_json::json!({
                "generation": generation,
                "provider": agent_type_to_db(&selection.target.agent_type),
                "from_provider": execution.worker_agent_type,
                "identity_kind": target_kind_to_db(Some(selection.target.kind)),
                "cli_session_id": selection.target.cli_session_id,
                "reason": reason,
            }),
        )?;
        // KT-1564 — a new assignment ends whatever a quota fallback remembered
        // about the previous one; the fallback records its own again afterwards.
        // The one exception is a move that is not back on the original worker.
        if !keep_quota_origin {
            clear_quota_origin(conn, exec_id)?;
        }
        get_task_execution(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("execution vanished after reassignment"))
    })
}

pub fn cancel_execution_tree(
    conn: &Connection,
    exec_id: &str,
    reason: &str,
    actor: &OrchestrationActor,
) -> Result<TaskExecution> {
    in_savepoint(conn, |conn| {
        let execution = get_task_execution(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("unknown task execution"))?;
        if execution.status.is_terminal() {
            return Ok(execution);
        }
        if let (Some(discussion_id), Some(dispatch_id)) = (
            execution.sub_discussion_id.as_deref(),
            execution.dispatch_job_id.as_deref(),
        ) {
            crate::db::agent_dispatch::cancel_for_discussion_by_id(
                conn,
                discussion_id,
                dispatch_id,
            )?;
        }
        crate::db::worker_offers::cancel_live_offers_for_execution(conn, exec_id)?;
        transition_execution(
            conn,
            exec_id,
            TaskExecutionStatus::Cancelled,
            actor,
            serde_json::json!({ "reason": reason, "cascade": true }),
        )?;
        conn.execute(
            "UPDATE task_executions SET outcome_reason = ?2 WHERE id = ?1",
            params![exec_id, reason],
        )?;
        // KT-1267 — the task status is deliberately left alone: the work may
        // already be integrated by hand, so the principal decides (done / todo).
        record_reconciliation_event(
            conn,
            "execution",
            exec_id,
            "cancelled",
            serde_json::json!({ "reason": reason }),
        )?;
        get_task_execution(conn, exec_id)?
            .ok_or_else(|| anyhow::anyhow!("execution vanished after cancellation"))
    })
}

// ─── Boot reconcile (persistence half; KT-322 wires the tree resume) ─────────

/// A conflict hold belongs to one rework attempt. Reassignment to a shell
/// worker releases the hold even if the server stops before its first turn.
fn awaiting_git_worker(conn: &Connection, execution: &TaskExecution) -> Result<bool> {
    if execution.status != TaskExecutionStatus::ChangesRequested
        || execution.worker_target_kind != Some(MessageTargetKind::DiscussionAgent)
    {
        return Ok(false);
    }
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_execution_events
         WHERE task_execution_id = ?1 AND action = ?2
           AND json_extract(changes_json, '$.to_attempt') = ?3
           AND json_extract(changes_json, '$.needs_git_worker') = 1)",
        params![execution.id, INTEGRATION_REWORKED, execution.attempt_no],
        |row| row.get(0),
    )?)
}

/// The set the boot reconcile flips to `Interrupted`. `Escalated` is not in it:
/// its human gate outlives a restart, so the boot leaves it as is (KT-2552).
const NON_TERMINAL_STATUSES: &[&str] = &[
    "Pending",
    "Provisioning",
    "Blocked",
    "Working",
    "AwaitingReview",
    "Approved",
    "ChangesRequested",
    "Integrating",
    "Validating",
    "Applying",
];

/// Flip every in-flight TaskExecution to `Interrupted` at boot, journaling each
/// move and preserving its origin, returning the ids that moved. At boot there is
/// no in-process driver. A merge waiting for a Git worker has no interrupted turn.
///
/// Unlike a bulk UPDATE, this reconcile is **non-destructive and journaled**
/// (DoD-3): each row is moved through the guarded `transition_execution`, so it
/// (a) records `interrupted_from_status` — the exact pre-interruption state the
/// §4bis resume needs — and (b) writes a `System`-attributed event `from →
/// Interrupted`. A reconcile that erased the origin or skipped the journal would
/// make the resume non-deterministic and the audit trail lie. Wiring this into
/// the boot sequence and the guarded per-state resume (using `saga_resume_action`
/// against real Git refs) is KT-322; KT-317 ships the primitive + its tests.
pub fn reconcile_stale_task_executions(conn: &Connection) -> Result<Vec<String>> {
    let placeholders = NON_TERMINAL_STATUSES
        .iter()
        .map(|_| "?")
        .collect::<Vec<_>>()
        .join(", ");
    let ids: Vec<String> = {
        let mut stmt = conn.prepare(&format!(
            "SELECT id FROM task_executions \
             WHERE status IN ({placeholders}) OR status IN ('Interrupted', 'Escalated')"
        ))?;
        // Bind to a local so the MappedRows temporary drops before `stmt`.
        let rows = stmt
            .query_map(
                rusqlite::params_from_iter(NON_TERMINAL_STATUSES.iter()),
                |row| row.get(0),
            )?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        rows
    };

    // The canonical boot-reconcile identity: a `System` actor a chat message
    // cannot forge (migration 127 widened the actor CHECK to admit it).
    let actor = OrchestrationActor {
        kind: PlanningActorKind::System,
        id: Some("boot-reconcile".into()),
        session_id: None,
        source_message_id: None,
        token_declared: false,
    };

    let mut moved = Vec::new();
    for id in ids {
        // Quiesce the exact durable response in the same savepoint as the
        // interrupt. `recover_after_restart` runs first and may have requeued a
        // Running job; it must not become claimable before Git classification.
        // Interrupted rows are quiesced too, so a crash during a previous boot
        // leaves no old response live; Escalated ones keep their gate (KT-2552).
        let transitioned = in_savepoint(conn, |conn| {
            let execution = get_task_execution(conn, &id)?
                .ok_or_else(|| anyhow::anyhow!("execution vanished during boot reconcile"))?;
            if awaiting_git_worker(conn, &execution)? {
                return Ok(false);
            }
            if let (Some(child), Some(dispatch_id)) = (
                execution.sub_discussion_id.as_deref(),
                execution.dispatch_job_id.as_deref(),
            ) {
                crate::db::agent_dispatch::cancel_for_discussion_by_id(conn, child, dispatch_id)?;
            }
            if matches!(
                execution.status,
                TaskExecutionStatus::Interrupted | TaskExecutionStatus::Escalated
            ) {
                return Ok(false);
            }
            transition_execution(
                conn,
                &id,
                TaskExecutionStatus::Interrupted,
                &actor,
                serde_json::json!({ "reason": "boot_reconcile" }),
            )
        })?;
        if transitioned {
            moved.push(id);
        }
    }
    Ok(moved)
}

/// All quiescent interrupted executions. A pending decision is included: the
/// prior process may have died after classifying but before applying it, and
/// boot must replay that durable decision instead of stranding the row.
pub fn list_interrupted_execution_ids(conn: &Connection) -> Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT e.id FROM task_executions e \
         WHERE e.status = 'Interrupted' \
         ORDER BY e.created_at, e.id",
    )?;
    let rows = statement
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    Ok(rows)
}

/// KT-2655 — older Windows builds joined ".kronn/worktrees" as one
/// component. Repair only that mixed segment, leaving the project path,
/// unrelated paths and retired rows' NULL canonical paths alone. Keep each
/// checkout and its history leases together if old claims conflict.
#[cfg(any(windows, test))]
fn repair_windows_worktree_paths(conn: &Connection) -> Result<usize> {
    const OLD: &str = r"\.kronn/worktrees\";
    const NATIVE: &str = r"\.kronn\worktrees\";
    let mut tx = conn.unchecked_transaction()?;
    // Scan each column once. In particular, do not scan all historical
    // workflow runs once per workspace.
    let mut paths = std::collections::BTreeMap::<String, Vec<(&str, &str, i64)>>::new();
    for (table, column) in [
        ("discussions", "workspace_path"),
        ("discussion_workspaces", "workspace_path"),
        ("discussion_workspaces", "canonical_path"),
        ("discussion_workspace_history_leases", "canonical_path"),
        ("workflow_runs", "workspace_path"),
    ] {
        let mut query = tx.prepare(&format!(
            "SELECT rowid, {column} FROM {table} WHERE instr({column}, ?1) > 0"
        ))?;
        let mut rows = query.query([OLD])?;
        while let Some(row) = rows.next()? {
            paths
                .entry(row.get(1)?)
                .or_default()
                .push((table, column, row.get(0)?));
        }
    }
    let mut changed = 0;
    'checkout: for (old, cells) in paths {
        let native = old.replace(OLD, NATIVE);
        let savepoint = tx.savepoint()?;
        for &(table, column, rowid) in &cells {
            let result = savepoint.execute(
                &format!("UPDATE {table} SET {column} = ?1 WHERE rowid = ?2"),
                params![native, rowid],
            );
            if let Err(rusqlite::Error::SqliteFailure(code, _)) = &result {
                if matches!(
                    code.extended_code.get(),
                    rusqlite::ffi::SQLITE_CONSTRAINT_TRIGGER
                        | rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
                ) {
                    // Roll back only this path. Its name still protects it
                    // from ownerless cleanup.
                    savepoint.finish()?;
                    tracing::warn!(path = ?old, "Conflicting Windows worktree claims; keeping the stored paths");
                    continue 'checkout;
                }
            }
            result?;
        }
        savepoint.commit()?;
        changed += cells.len();
    }
    tx.commit()?;
    Ok(changed)
}

// Before any lease recovery, run reconciliation or checkout cleanup.
#[cfg(windows)]
inventory::submit! { super::BootStep { order: 5, run: |conn, _| {
    anyhow::Context::context(repair_windows_worktree_paths(conn),
        "Cannot reconcile Windows worktree paths and ownership before cleanup")?;
    Ok(())
} } }

fn boot_recover_commit_leases(conn: &Connection, boot: &mut super::BootReport) -> Result<()> {
    if !boot.recover_commit_leases {
        return Ok(());
    }
    let recovered = anyhow::Context::context(
        recover_spawned_commit_leases_after_restart(conn),
        "Failed to reconcile spawned commit leases after restart",
    )?;
    if recovered > 0 {
        tracing::info!(
            "Reconciled {recovered} spawned commit lease(s) left by the previous backend"
        );
    }
    Ok(())
}
inventory::submit! { super::BootStep { order: 10, run: boot_recover_commit_leases } }

#[cfg(test)]
#[path = "orchestration_tests.rs"]
mod tests;
