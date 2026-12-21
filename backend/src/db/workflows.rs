pub use super::ReconciledRun;
use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use crate::models::*;

// ─── Helper ─────────────────────────────────────────────────────────────────
use super::parse_dt;

fn steps_with_durable_ids(
    steps: &[WorkflowStep],
    previous: Option<&[WorkflowStep]>,
    used: &mut std::collections::HashSet<String>,
) -> Vec<WorkflowStep> {
    steps
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, mut step)| {
            let previous_id = previous.and_then(|old_steps| {
                old_steps
                    .iter()
                    .find(|old| old.name == step.name)
                    .or_else(|| old_steps.get(index))
                    .and_then(|old| old.id.as_ref())
            });
            let submitted_id = step
                .id
                .as_ref()
                .filter(|id| Uuid::parse_str(id).is_ok() && !used.contains(id.as_str()));
            let preserved_id =
                previous_id.filter(|id| Uuid::parse_str(id).is_ok() && !used.contains(id.as_str()));
            let id = submitted_id
                .or(preserved_id)
                .cloned()
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            used.insert(id.clone());
            step.id = Some(id);
            step
        })
        .collect()
}

fn parse_run_status(s: &str) -> RunStatus {
    match s {
        "Pending" => RunStatus::Pending,
        "Running" => RunStatus::Running,
        "Success" => RunStatus::Success,
        "Partial" => RunStatus::Partial,
        "Failed" => RunStatus::Failed,
        "Cancelled" => RunStatus::Cancelled,
        "WaitingApproval" => RunStatus::WaitingApproval,
        "StoppedByGuard" => RunStatus::StoppedByGuard,
        "Interrupted" => RunStatus::Interrupted,
        "WaitingQuota" => RunStatus::WaitingQuota,
        "Routed" => RunStatus::Routed,
        _ => RunStatus::Pending,
    }
}

fn run_status_str(s: &RunStatus) -> &'static str {
    match s {
        RunStatus::Pending => "Pending",
        RunStatus::Running => "Running",
        RunStatus::Success => "Success",
        RunStatus::Partial => "Partial",
        RunStatus::Failed => "Failed",
        RunStatus::Cancelled => "Cancelled",
        RunStatus::WaitingApproval => "WaitingApproval",
        RunStatus::StoppedByGuard => "StoppedByGuard",
        RunStatus::Interrupted => "Interrupted",
        RunStatus::WaitingQuota => "WaitingQuota",
        RunStatus::Routed => "Routed",
    }
}

/// 0.8.11 (B5) — reconcile workflow runs left `Running`/`Pending` when the
/// backend process died mid-run (crash, container restart, `kill -9`,
/// dev-watcher reload). Without this they stay "Running" forever, poison the
/// active-runs badge, and make a cron's "did the last run succeed?" check read a
/// zombie as in-progress. Flips rows older than `stale_after_secs` to the
/// terminal `Interrupted` status (distinct from `Failed`). Mirrors
/// `audit_runs::reconcile_stale_runs`. Returns the number reconciled.
/// A run flipped to `Interrupted` by the boot reconcile — enough info to fire
/// the failure webhook for it. The process that would normally have notified
/// (the engine spawn's tail) died with the run, so the boot path is the ONLY
/// place an Interrupted notification can originate.
pub fn reconcile_stale_runs(
    conn: &Connection,
    stale_after_secs: i64,
) -> Result<Vec<ReconciledRun>> {
    let cutoff = (Utc::now() - chrono::Duration::seconds(stale_after_secs)).to_rfc3339();
    let now_rfc = Utc::now().to_rfc3339();
    // Select-then-update is race-free here: the caller holds the single
    // shared connection for both statements.
    let mut stmt = conn.prepare(
        "SELECT r.id, COALESCE(w.name, r.workflow_id), r.started_at
         FROM workflow_runs r LEFT JOIN workflows w ON w.id = r.workflow_id
         WHERE r.status IN ('Running', 'Pending') AND r.started_at < ?1",
    )?;
    let flipped: Vec<ReconciledRun> = stmt
        .query_map(params![cutoff], |row| {
            Ok(ReconciledRun {
                run_id: row.get(0)?,
                workflow_name: row.get(1)?,
                started_at: row.get(2)?,
            })
        })?
        .collect::<std::result::Result<_, _>>()?;
    if !flipped.is_empty() {
        conn.execute(
            "UPDATE workflow_runs SET
                status = 'Interrupted',
                finished_at = COALESCE(finished_at, ?2)
             WHERE status IN ('Running', 'Pending') AND started_at < ?1",
            params![cutoff, now_rfc],
        )?;
        // Live Page launches read the shared-run projection, not this table.
        for reconciled in &flipped {
            if let Some(run) = get_run(conn, &reconciled.run_id)? {
                crate::db::shared_runs::sync_workflow(conn, &run)?;
            }
        }
    }
    Ok(flipped)
}

// ─── Workflows CRUD ─────────────────────────────────────────────────────────

/// Prefix used for batch-placeholder workflow rows (Phase 1b).
/// Batch runs live in `workflow_runs` which has a NOT NULL FK on
/// `workflows.id`. Rather than relaxing the constraint we insert a minimal
/// placeholder workflow row per Quick Prompt and filter it out of the
/// user-facing workflow list.
pub const BATCH_WORKFLOW_PREFIX: &str = "qp:";

/// The columns `row_to_workflow` reads, in its order.
const WORKFLOW_COLUMNS: &str = "id, name, project_id, trigger_json, steps_json, actions_json,
                safety_json, workspace_config_json, concurrency_limit, enabled,
                created_at, updated_at, guards, artifacts, on_failure, exec_allowlist, variables,
                pinned, concurrency_key, project_scope_json, retention_json, refs_json, shadow_json";

/// Records why Kronn disabled `id` on its own; no-op if it is enabled.
pub fn mark_auto_disabled(
    conn: &Connection,
    id: &str,
    reason: AutoDisableReason,
    by: &str,
    summary: &str,
) -> Result<()> {
    conn.execute(
        "UPDATE workflows SET disabled_reason = ?2, disabled_at = ?3, disabled_by = ?4,
                disabled_summary = ?5
          WHERE id = ?1 AND enabled = 0",
        params![id, reason.as_db_str(), Utc::now().to_rfc3339(), by, summary],
    )?;
    Ok(())
}

/// KT-2339 — disables an enabled workflow and records why in the same write.
/// False when it was already disabled: whoever pauses it tells the owner once.
pub fn pause_workflow(
    conn: &Connection,
    id: &str,
    reason: AutoDisableReason,
    by: &str,
    summary: &str,
) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE workflows SET enabled = 0, disabled_reason = ?2, disabled_at = ?3,
                disabled_by = ?4, disabled_summary = ?5
          WHERE id = ?1 AND enabled = 1",
        params![id, reason.as_db_str(), Utc::now().to_rfc3339(), by, summary],
    )?;
    Ok(changed == 1)
}

/// Forgets why a workflow was disabled (a human enabled it).
pub fn clear_auto_disabled(conn: &Connection, id: &str) -> Result<()> {
    conn.execute(
        "UPDATE workflows SET disabled_reason = NULL, disabled_at = NULL, disabled_by = NULL,
                disabled_summary = NULL
          WHERE id = ?1",
        params![id],
    )?;
    Ok(())
}

/// Workflows Kronn disabled on its own that no human has enabled since,
/// most recent first.
pub fn list_auto_disabled(conn: &Connection) -> Result<Vec<AutoDisabledWorkflow>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, project_id, trigger_json, disabled_reason, disabled_at,
                COALESCE(disabled_by, ''), COALESCE(disabled_summary, '')
           FROM workflows
          WHERE enabled = 0 AND disabled_reason IS NOT NULL
          ORDER BY disabled_at DESC, name",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, Option<String>>(5)?,
            row.get::<_, String>(6)?,
            row.get::<_, String>(7)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, name, project_id, trigger, reason, at, by, summary) = row?;
        let Some(reason) = AutoDisableReason::from_db_str(&reason) else {
            continue;
        };
        out.push(AutoDisabledWorkflow {
            id,
            name,
            project_id,
            trigger: serde_json::from_str(&trigger).unwrap_or(WorkflowTrigger::Manual),
            reason,
            disabled_at: at.map(parse_dt).unwrap_or_else(Utc::now),
            disabled_by: by,
            summary,
            enabled: false,
            pending_lines: Vec::new(),
            unlisted_approvals: 0,
            sub_workflow_ids: Vec::new(),
            disabled_sub_workflow: None,
        });
    }
    Ok(out)
}

pub fn list_workflows(conn: &Connection) -> Result<Vec<Workflow>> {
    // Filter out batch placeholders (prefix "qp:") — they shouldn't show
    // up in the Workflows page, they're a plumbing detail for the FK.
    let mut stmt = conn.prepare(&format!(
        "SELECT {WORKFLOW_COLUMNS}
         FROM workflows WHERE id NOT LIKE 'qp:%' ORDER BY updated_at DESC"
    ))?;

    let workflows = stmt
        .query_map([], |row| Ok(row_to_workflow(row)))?
        .filter_map(|r| r.ok())
        .collect();

    Ok(workflows)
}

/// `list_workflows` for one project, in the same order: the rows of the other
/// projects are neither read nor parsed.
pub fn list_workflows_for_project(conn: &Connection, project_id: &str) -> Result<Vec<Workflow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {WORKFLOW_COLUMNS}
         FROM workflows WHERE id NOT LIKE 'qp:%' AND project_id = ?1 ORDER BY updated_at DESC"
    ))?;
    let workflows = stmt
        .query_map(params![project_id], |row| Ok(row_to_workflow(row)))?
        .filter_map(|r| r.ok())
        .collect();
    Ok(workflows)
}

pub fn get_workflow(conn: &Connection, id: &str) -> Result<Option<Workflow>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {WORKFLOW_COLUMNS}
         FROM workflows WHERE id = ?1"
    ))?;

    let wf = stmt
        .query_row(params![id], |row| Ok(row_to_workflow(row)))
        .ok();

    Ok(wf)
}

/// Ensure a placeholder workflow row exists for a Quick Prompt, used as the
/// FK target for batch workflow runs. Idempotent — returns the placeholder
/// workflow id (always `qp:<qp_id>`) whether it was created or already existed.
///
/// The placeholder is filtered out of `list_workflows` so it doesn't pollute
/// the Workflows page UI.
pub fn ensure_batch_placeholder_workflow(
    conn: &Connection,
    qp_id: &str,
    qp_name: &str,
    project_id: Option<&str>,
) -> Result<String> {
    let placeholder_id = format!("{}{}", BATCH_WORKFLOW_PREFIX, qp_id);
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT OR IGNORE INTO workflows (id, name, project_id, trigger_json, steps_json,
         actions_json, safety_json, workspace_config_json, concurrency_limit, enabled,
         created_at, updated_at)
         VALUES (?1, ?2, ?3, '\"Manual\"', '[]', '[]', '{}', NULL, NULL, 0, ?4, ?4)",
        params![
            placeholder_id,
            format!("[batch placeholder] {}", qp_name),
            project_id,
            now,
        ],
    )?;
    Ok(placeholder_id)
}

/// List all batch runs along with their parent workflow name + run sequence.
///
/// The sidebar consumes this to render a clickable pastille on each batch group
/// that takes the user back to the workflow run that spawned it. Kept as a
/// single DB query + per-batch resolution so the cost is ~O(N batches) rather
/// than ~O(N discussions): N_batches is typically small (<100) even with heavy
/// cron usage.
///
/// Manual batches (no `parent_run_id`) return `None` for the parent fields.
pub fn list_batch_run_summaries(conn: &Connection) -> Result<Vec<BatchRunSummary>> {
    let sql = format!(
        "SELECT {} FROM workflow_runs WHERE run_type = 'batch' ORDER BY started_at DESC",
        workflow_run_cols_without_outputs()
    );
    let mut stmt = conn.prepare(&sql)?;
    let batch_runs: Vec<WorkflowRun> = stmt
        .query_map([], |row| Ok(row_to_run(row)))?
        .filter_map(|r| r.ok())
        .collect();

    // Cache workflow-id → (name, ordered_run_ids) so N batches with the same
    // parent workflow only hit the DB once.
    let mut workflow_cache: std::collections::HashMap<String, (Option<String>, Vec<String>)> =
        std::collections::HashMap::new();
    // Cache qp-id → (name, icon) for the same reason (batches of the same QP
    // run thousands of times on a cron; skip redundant lookups).
    let mut qp_cache: std::collections::HashMap<String, (Option<String>, Option<String>)> =
        std::collections::HashMap::new();

    let mut out = Vec::with_capacity(batch_runs.len());
    for br in batch_runs {
        // Resolve the Quick Prompt that this batch fans out. Batch runs have
        // a virtual workflow id of the form "qp:<uuid>" (see BATCH_WORKFLOW_PREFIX)
        // — strip the prefix and look up the QP by its real id. None if the
        // QP was deleted after the batch ran.
        let (quick_prompt_id, quick_prompt_name, quick_prompt_icon) = {
            if let Some(qp_id) = br.workflow_id.strip_prefix(BATCH_WORKFLOW_PREFIX) {
                let qp_id = qp_id.to_string();
                let (name, icon) = if let Some(cached) = qp_cache.get(&qp_id) {
                    cached.clone()
                } else {
                    // Fallback to None on DB errors so the whole summary list
                    // doesn't fail because of one corrupt row, but log so the
                    // degradation is visible in prod logs instead of silent.
                    let fetched = match crate::db::quick_prompts::get_quick_prompt(conn, &qp_id) {
                        Ok(qp) => qp,
                        Err(e) => {
                            tracing::warn!(
                                "list_batch_run_summaries: failed to load QP {}: {}",
                                qp_id,
                                e
                            );
                            None
                        }
                    };
                    let pair = (
                        fetched.as_ref().map(|qp| qp.name.clone()),
                        fetched.as_ref().map(|qp| qp.icon.clone()),
                    );
                    qp_cache.insert(qp_id.clone(), pair.clone());
                    pair
                };
                (Some(qp_id), name, icon)
            } else {
                (None, None, None)
            }
        };

        // Only the parent's workflow and its place among that workflow's runs
        // are shown. `get_run` also rebuilt every sub-run's metrics for each
        // parent: 20-25 s for 43 batches on a real base (KT-983).
        let (parent_workflow_id, parent_workflow_name, parent_run_sequence) =
            if let Some(ref parent_id) = br.parent_run_id {
                let parent: Option<(String, String)> = conn
                    .query_row(
                        "SELECT workflow_id, started_at FROM workflow_runs WHERE id = ?1",
                        params![parent_id],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()?;
                match parent {
                    Some((wf_id, started_at)) => {
                        let name = match workflow_cache.get(&wf_id) {
                            Some((name, _)) => name.clone(),
                            None => {
                                let name: Option<String> = conn
                                    .query_row(
                                        "SELECT name FROM workflows WHERE id = ?1",
                                        params![wf_id],
                                        |row| row.get(0),
                                    )
                                    .optional()?;
                                workflow_cache.insert(wf_id.clone(), (name.clone(), Vec::new()));
                                name
                            }
                        };
                        // Run #1 is the oldest, as users count "the 3rd run of my cron".
                        let seq: i64 = conn.query_row(
                            "SELECT COUNT(*) FROM workflow_runs \
                             WHERE workflow_id = ?1 AND started_at <= ?2",
                            params![wf_id, started_at],
                            |row| row.get(0),
                        )?;
                        (
                            Some(wf_id),
                            name,
                            u32::try_from(seq).ok().filter(|n| *n > 0),
                        )
                    }
                    None => (None, None, None),
                }
            } else {
                (None, None, None)
            };

        out.push(BatchRunSummary {
            run_id: br.id,
            batch_name: br.batch_name,
            batch_total: br.batch_total,
            batch_completed: br.batch_completed,
            batch_failed: br.batch_failed,
            batch_no_response: br.batch_no_response,
            status: br.status,
            quick_prompt_id,
            quick_prompt_name,
            quick_prompt_icon,
            parent_run_id: br.parent_run_id,
            parent_workflow_id,
            parent_workflow_name,
            parent_run_sequence,
            // Filled from the live registries by the API, not from rows.
            live_work: false,
        });
    }

    Ok(out)
}

/// KT-2209 — the batch runs one of whose children has work registered under
/// one of `keys` (cancel-registry and agent-runtime keys): the child's own id
/// (a stream), one of its dispatches' ids, or `agent-job:<id>` of one of its
/// resume jobs — the keys a batch delete checks.
pub fn batch_runs_with_live_keys(
    conn: &Connection,
    keys: &[String],
) -> Result<std::collections::HashSet<String>> {
    if keys.is_empty() {
        return Ok(Default::default());
    }
    let keys = serde_json::to_string(keys)?;
    let runs = conn
        .prepare(
            "WITH live(key) AS (SELECT value FROM json_each(?1)),
                  children(id) AS (
                      SELECT d.id FROM discussions d WHERE d.id IN (SELECT key FROM live)
                      UNION SELECT j.discussion_id FROM agent_dispatch_jobs j
                             WHERE j.id IN (SELECT key FROM live)
                      UNION SELECT r.discussion_id FROM agent_resume_jobs r
                             WHERE 'agent-job:' || r.id IN (SELECT key FROM live))
             SELECT DISTINCT run.id FROM children
               JOIN discussions d ON d.id = children.id
               JOIN workflow_runs run ON run.id = d.workflow_run_id
              WHERE run.run_type = 'batch'",
        )?
        .query_map([keys], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(runs)
}

/// Result of [`delete_batch_run_with_discussions`].
#[derive(Debug)]
pub struct DeletedBatchSummary {
    pub run_id: String,
    pub discussions_deleted: usize,
}

/// Delete a batch workflow run AND every child discussion linked to it.
///
/// We can't rely on the FK cascade alone: `discussions.workflow_run_id` is
/// `ON DELETE SET NULL`, which would just unlink the discs (orphan them with
/// their messages) — not what the user wants when they click "delete batch".
///
/// Behaviour:
/// - Verifies the run exists AND is `run_type = 'batch'` (refuses to delete
///   linear runs by accident).
/// - Deletes child discussions and archived AI-judge discussions first (which
///   cascade to their messages), then the batch run row.
/// - Wrapped in a transaction so partial state is impossible on failure.
///
/// Returns the count of discussions actually deleted (handy for the frontend
/// confirmation toast: "Batch + 12 discussions supprimés").
pub fn delete_batch_run_with_discussions(
    conn: &Connection,
    run_id: &str,
) -> Result<DeletedBatchSummary> {
    delete_batch_run_checked(conn, run_id, |_, _| Ok(())).map(|(summary, ())| summary)
}

/// KT-2209 — [`delete_batch_run_with_discussions`], with `inside` run in the
/// deleting transaction on the children's ids before any row goes: its
/// refusal (an `Err`) rolls back everything it changed too, so a refused
/// delete leaves no state changed.
pub fn delete_batch_run_checked<T>(
    conn: &Connection,
    run_id: &str,
    inside: impl FnOnce(&Connection, &[String]) -> Result<T>,
) -> Result<(DeletedBatchSummary, T)> {
    // Validate that the target is a batch run, not a linear one.
    let run =
        get_run(conn, run_id)?.ok_or_else(|| anyhow::anyhow!("Batch run not found: {}", run_id))?;
    if run.run_type != "batch" {
        anyhow::bail!(
            "Refusing to delete: run {} is type '{}', not 'batch'. \
             Use the workflow run delete endpoint for linear runs.",
            run_id,
            run.run_type
        );
    }

    conn.execute_batch("BEGIN")?;
    let tx_result: Result<(usize, T)> = (|| {
        let children: Vec<String> = conn
            .prepare("SELECT id FROM discussions WHERE workflow_run_id = ?1 ORDER BY id")?
            .query_map([run_id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<_>>()?;
        let inside = inside(conn, &children)?;
        let mut judge_stmt = conn.prepare(
            "SELECT judge_discussion_id FROM batch_compare_judge_runs
             WHERE run_id = ?1 AND judge_discussion_id IS NOT NULL",
        )?;
        let judge_ids = judge_stmt
            .query_map([run_id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(judge_stmt);
        let mut n_discs: usize = conn.execute(
            "DELETE FROM discussions WHERE workflow_run_id = ?1",
            params![run_id],
        )?;
        for judge_id in judge_ids {
            n_discs += conn.execute("DELETE FROM discussions WHERE id = ?1", [judge_id])?;
        }
        conn.execute("DELETE FROM workflow_runs WHERE id = ?1", params![run_id])?;
        // KT-1492: the deleted rooms' settings are gone (trigger); what their
        // levels approved is taken back before the commit, or not at all.
        crate::db::trust::withdraw(conn, "Kronn (batch run rooms deleted)")?;
        Ok((n_discs, inside))
    })();

    match tx_result {
        Ok((n, inside)) => {
            conn.execute_batch("COMMIT")?;
            Ok((
                DeletedBatchSummary {
                    run_id: run_id.to_string(),
                    discussions_deleted: n,
                },
                inside,
            ))
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

// ─── Batch run creation (pure, reusable from HTTP + workflow runner) ───────

/// Resolve the connection from the comparison target. Inherit the Quick Prompt
/// connection only when running its own agent without an explicit override.
pub fn connection_for_batch_item(
    qp_agent: &crate::models::AgentType,
    qp_connection_id: Option<&str>,
    target: Option<&BatchAgentOverride>,
) -> Option<String> {
    match target {
        Some(target) => target.connection_id.clone().or_else(|| {
            (&target.agent == qp_agent)
                .then(|| qp_connection_id.map(str::to_string))
                .flatten()
        }),
        None => qp_connection_id.map(str::to_string),
    }
}

/// Per-item execution target used by Compare mode. Keeping the tier next to
/// the agent is important: two rows may intentionally run the same agent at
/// different model tiers.
pub struct BatchAgentOverride {
    pub agent: crate::models::AgentType,
    pub tier: crate::models::ModelTier,
    pub connection_id: Option<String>,
    /// Concrete model resolved from a named HTTP connection at launch time.
    /// This remains visible even before a reply arrives or when the call fails.
    pub model: Option<String>,
}

/// One row of the batch input — title, fully-rendered prompt, and an
/// optional per-item agent+tier override. The override lets the caller fan
/// out the SAME prompt across MULTIPLE execution targets (Compare mode) —
/// when `None`, the QP's default agent and tier are used.
pub struct BatchItemInput {
    pub title: String,
    pub prompt: String,
    pub agent_override: Option<BatchAgentOverride>,
}

/// Input for [`create_batch_run`]. Everything needed to build a batch
/// workflow run plus its N child discussions in a single transaction.
pub struct CreateBatchRunInput<'a> {
    pub quick_prompt: &'a QuickPrompt,
    /// One entry per child discussion. Title + rendered prompt +
    /// optional per-item agent override (Compare-agents mode). The
    /// caller is responsible for template substitution on the prompt.
    pub items: Vec<BatchItemInput>,
    /// Display name of the batch group, e.g. "Cadrage to-Frame — 10 avr 14:00".
    pub batch_name: Option<String>,
    /// Optional project to attach all child discussions to. Overrides the QP's
    /// default project when set; otherwise falls back to `quick_prompt.project_id`.
    pub project_id: Option<String>,
    /// Parent linear workflow run id when this batch is spawned from a
    /// `BatchQuickPrompt` step. `None` for top-level batches triggered from the UI.
    pub parent_run_id: Option<String>,
    /// Pseudo + avatar for message attribution on the initial user message.
    pub author_pseudo: Option<String>,
    pub author_avatar_email: Option<String>,
    /// Discussion language, e.g. "fr". Falls back to "fr" if empty.
    pub language: String,
    /// Workspace mode for each child discussion. `"Direct"` (default) runs
    /// all children in the project's main working tree — fine for read-only
    /// analysis batches. `"Isolated"` gives each child its own git worktree
    /// and branch, made when its agent is first dispatched (KT-2209,
    /// `api/discussions/streaming.rs`), named after the title and the
    /// discussion id. Essential when the agents write code in parallel,
    /// otherwise they clobber each other in the main tree.
    pub workspace_mode: String,
    /// KT-2209 — the commit an Isolated child's worktree starts from. `None`:
    /// the project's default branch. Kept in the run's `trigger_context`
    /// (`base_branch`), where the dispatch reads it back.
    pub base_branch: Option<String>,
    pub chain_prompt_ids: Vec<String>,
    pub chain_batch_items: Vec<Option<String>>,
    pub group_concurrency_limit: Option<u32>,
}

/// Result of [`create_batch_run`] — the ids the caller needs to fan out or
/// broadcast.
pub struct CreateBatchRunOutput {
    pub run_id: String,
    pub discussion_ids: Vec<String>,
    pub batch_total: u32,
}

/// Create a batch workflow run + N child discussions atomically.
///
/// Callable from both:
/// - the HTTP handler `POST /api/quick-prompts/:id/batch` (top-level batch,
///   `parent_run_id = None`)
/// - the workflow step executor for `StepType::BatchQuickPrompt` (chained
///   batch, where `parent_run_id = Some(linear_run.id)` links back to the
///   linear parent run)
///
/// The whole creation runs in a single transaction: placeholder workflow row,
/// the batch run, and all child discussions + their initial messages. On any
/// error the transaction is rolled back and nothing is persisted.
pub fn create_batch_run(
    conn: &Connection,
    input: CreateBatchRunInput,
) -> Result<CreateBatchRunOutput> {
    create_batch_run_with_identities(conn, input, None, &[])
}

/// Variant used by secret-bearing launches: identities are allocated before
/// the transaction so encrypted snapshots can be durably bound before agent
/// dispatch rows become visible.
pub fn create_batch_run_with_identities(
    conn: &Connection,
    input: CreateBatchRunInput,
    assigned_run_id: Option<String>,
    assigned_discussion_ids: &[String],
) -> Result<CreateBatchRunOutput> {
    create_batch_run_with_launch_settings(
        conn,
        input,
        assigned_run_id,
        assigned_discussion_ids,
        None,
    )
}

/// The single-QP launch captures provider controls in the same transaction as
/// its child discussion and dispatch job. Legacy/compare batch callers retain
/// their own target resolution instead of inheriting the QP's controls.
pub fn create_batch_run_with_launch_settings(
    conn: &Connection,
    input: CreateBatchRunInput,
    assigned_run_id: Option<String>,
    assigned_discussion_ids: &[String],
    model_tiers: Option<&crate::models::ModelTiersConfig>,
) -> Result<CreateBatchRunOutput> {
    let batch_total = input.items.len() as u32;
    let run_id = assigned_run_id.unwrap_or_else(|| Uuid::new_v4().to_string());
    let now = Utc::now();
    let qp = input.quick_prompt;
    // A comparison score is only meaningful for the exact prompt revision it
    // graded. Stamp the current immutable QP version into trigger_context so
    // later edits cannot make historical ratings float against an unknown body.
    let originating_version = crate::db::quick_prompts::current_version_index(conn, &qp.id)
        .ok()
        .flatten();

    let run = WorkflowRun {
        outcome: None,
        id: run_id.clone(),
        // Batch runs are not tied to a saved Workflow — reuse the QP id as the
        // virtual workflow id so the existing list_runs(workflow_id) query still
        // works and users can view all runs for a QP in one place.
        workflow_id: format!("{}{}", BATCH_WORKFLOW_PREFIX, qp.id),
        status: RunStatus::Running,
        trigger_context: Some(serde_json::json!({
            "type": "batch",
            "quick_prompt_id": qp.id,
            "quick_prompt_name": qp.name,
            "quick_prompt_version": originating_version,
            "batch_size": batch_total,
            "parent_run_id": input.parent_run_id,
            "base_branch": input.base_branch,
        })),
        step_results: vec![],
        tokens_used: 0,
        shadow_tokens_used: 0,
        workspace_path: None,
        started_at: now,
        finished_at: None,
        run_type: "batch".into(),
        batch_total,
        batch_completed: 0,
        batch_failed: 0,
        batch_no_response: 0,
        batch_name: input.batch_name.clone(),
        parent_run_id: input.parent_run_id.clone(),
        state: ::std::collections::HashMap::new(),
        produced_branches: vec![],
        concurrency_key: None,
        triggered_by_run_id: None,
        project_id: None,
        parent_workflow_id: None,
        parent_workflow_name: None,
        parent_run_started_at: None,
    };

    let lang = if input.language.is_empty() {
        "fr".to_string()
    } else {
        input.language
    };
    // Request's project_id overrides QP's default when set.
    let effective_project_id = input.project_id.clone().or_else(|| qp.project_id.clone());
    let workspace_mode = if input.workspace_mode.is_empty() {
        "Direct".to_string()
    } else {
        input.workspace_mode
    };

    let discussions: Vec<(Discussion, DiscussionMessage, Option<String>)> = input
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| {
            let disc_id = assigned_discussion_ids
                .get(index)
                .cloned()
                .unwrap_or_else(|| Uuid::new_v4().to_string());
            let initial_message = DiscussionMessage {
                recovered_partial: false,
                session_tokens_at_message: None,
                author_cli_ordinal: None,
                session_continuity: None,
                access: None,
                kind: Default::default(),
                model: None,
                lint_report: None,
                id: Uuid::new_v4().to_string(),
                role: MessageRole::User,
                channel: crate::models::MessageChannel::Main,
                content: item.prompt.clone(),
                agent_type: None,
                timestamp: now,
                tokens_used: 0,
                auth_mode: None,
                model_tier: None,
                cost_usd: None,
                author_pseudo: input.author_pseudo.clone(),
                author_avatar_email: input.author_avatar_email.clone(),
                source_msg_id: None,
                duration_ms: None,
                target_agent: None,
                reply_to_message_id: None,
            };
            // Per-item execution target (Compare mode) falls back to the
            // QP's default agent+tier for classic vary-the-input batches.
            let effective_agent = item
                .agent_override
                .as_ref()
                .map(|target| target.agent.clone())
                .unwrap_or_else(|| qp.agent.clone());
            let effective_tier = item
                .agent_override
                .as_ref()
                .map(|target| target.tier)
                .unwrap_or(qp.tier);
            // the target decides which connection the
            // child discussion runs through.
            let effective_connection_id = connection_for_batch_item(
                &qp.agent,
                qp.connection_id.as_deref(),
                item.agent_override.as_ref(),
            );
            let discussion = Discussion {
                connection_id: effective_connection_id,
                awaiting_agent: false,
                agent_running: false,
                id: disc_id,
                project_id: effective_project_id.clone(),
                title: item.title.clone(),
                agent: effective_agent.clone(),
                language: lang.clone(),
                participants: vec![effective_agent],
                messages: vec![initial_message.clone()],
                message_count: 1,
                non_system_message_count: 1,
                skill_ids: qp.skill_ids.clone(),
                // 0.8.5 — QP bindings now flow into the child discussion so
                // a "compare agents", "batch run", or QP-chain spawn inherits
                // the persona + directives picked at the QP level. Pre-0.8.5
                // these were always empty.
                profile_ids: qp.profile_ids.clone(),
                directive_ids: qp.directive_ids.clone(),
                archived: false,
                pinned: false,
                workspace_mode: workspace_mode.clone(),
                workspace_path: None,
                worktree_branch: None,
                tier: effective_tier,
                // Classic batches inherit the QP's provider-specific model.
                // Compare targets must resolve from their own agent+tier pair:
                // copying e.g. a Claude model override onto Codex is invalid.
                model: item
                    .agent_override
                    .as_ref()
                    .and_then(|target| target.model.clone())
                    .or_else(|| {
                        item.agent_override
                            .is_none()
                            .then(|| qp.agent_settings.as_ref().and_then(|s| s.model.clone()))
                            .flatten()
                    }),
                pin_first_message: false,
                summary_cache: None,
                summary_up_to_msg_idx: None,
                summary_strategy: crate::models::SummaryStrategy::OnDemand,
                introspection_call_count: 0,
                shared_id: None,
                shared_with: vec![],
                workflow_run_id: Some(run_id.clone()),
                test_mode_restore_branch: None,
                test_mode_stash_ref: None,
                created_at: now,
                updated_at: now,
            };
            (
                discussion,
                initial_message,
                input.chain_batch_items.get(index).cloned().flatten(),
            )
        })
        .collect();

    let discussion_ids: Vec<String> = discussions.iter().map(|(d, _, _)| d.id.clone()).collect();

    // 0.8.5 — resolve the CURRENT QP version once outside the loop. The
    // version_index is stamped on every spawned discussion so the metrics
    // aggregator can group "what was the QP body that produced this run".
    // `None` means the QP has no snapshot (legacy QP pre-0.8.5 without a
    // backfill); the discussion-level columns stay NULL in that case.
    // Single transaction: placeholder workflow + run + all discussions/messages.
    conn.execute_batch("BEGIN")?;
    let tx_result: Result<()> = (|| {
        ensure_batch_placeholder_workflow(conn, &qp.id, &qp.name, qp.project_id.as_deref())?;
        insert_run(conn, &run)?;
        for (index, (disc, msg, batch_item)) in discussions.iter().enumerate() {
            crate::db::discussions::insert_discussion(conn, disc)?;
            if let Some(tiers) = model_tiers.filter(|_| input.items[index].agent_override.is_none())
            {
                crate::db::discussion_launch_settings::capture(conn, disc, qp, tiers)?;
            }
            let trigger_sort_order = crate::db::discussions::insert_message(conn, &disc.id, msg)?;
            let context_link = if let Some(parent_id) = input.parent_run_id.as_deref() {
                ("workflow", parent_id)
            } else if crate::db::execution_variable_snapshots::snapshot_id_for_run(
                conn,
                "quick_prompt_batch_item",
                &disc.id,
            )?
            .is_some()
            {
                ("quick_prompt_batch_item", disc.id.as_str())
            } else {
                ("quick_prompt_compare", run_id.as_str())
            };
            crate::db::execution_variable_snapshots::insert_execution_context_message(
                conn,
                &disc.id,
                context_link.0,
                context_link.1,
            )?;
            if let Some(target) = input.items[index].agent_override.as_ref() {
                let mut message_target = crate::models::MessageTarget::agent(target.agent.clone())
                    .with_tier(target.tier);
                if let Some(connection_id) = target.connection_id.as_deref() {
                    message_target = message_target.with_connection(connection_id);
                }
                crate::db::discussions::replace_message_targets(conn, &msg.id, &[message_target])?;
            }
            let job_id = Uuid::new_v4().to_string();
            let dedupe_key = format!("message:{}", msg.id);
            crate::db::agent_dispatch::enqueue_with_connection(
                conn,
                crate::db::agent_dispatch::NewAgentDispatchJob {
                    id: &job_id,
                    discussion_id: &disc.id,
                    trigger_message_id: &msg.id,
                    trigger_sort_order,
                    dedupe_key: &dedupe_key,
                    agent_override: None,
                    chain_prompt_ids: &input.chain_prompt_ids,
                    batch_item: batch_item.as_deref(),
                    group_id: Some(&run_id),
                    group_concurrency_limit: input.group_concurrency_limit,
                },
                connection_for_batch_item(
                    &qp.agent,
                    qp.connection_id.as_deref(),
                    input.items[index].agent_override.as_ref(),
                )
                .as_deref(),
            )?;
            // Every batch child is owed an agent run. Mark it so a
            // restart before the agent starts (queued, or the HTTP path's
            // front-driven /run) is caught by the boot reconcile instead of
            // leaving a dead discussion. Cleared when the agent delivers.
            crate::db::discussions::set_awaiting_agent(conn, &disc.id, true)?;
            // Stamp the QP lineage. Skipped when the QP has no version
            // snapshot — the column simply stays NULL and the metrics
            // aggregator excludes the row.
            if let Some(v) = originating_version {
                crate::db::discussions::set_originating_qp(conn, &disc.id, &qp.id, v)?;
            }
        }
        Ok(())
    })();
    if let Err(e) = tx_result {
        let _ = conn.execute_batch("ROLLBACK");
        return Err(e);
    }
    conn.execute_batch("COMMIT")?;

    Ok(CreateBatchRunOutput {
        run_id,
        discussion_ids,
        batch_total,
    })
}

/// Recreate a batch from its durable execution intent.
///
/// Agent type, tier and named HTTP connection are preserved. The concrete
/// model is deliberately resolved again from the current connection settings:
/// a retry should follow today's `economy/default/reasoning` mapping instead
/// of pinning a model that may have been replaced or removed since the run.
pub fn retry_batch_run(
    conn: &Connection,
    old_run_id: &str,
    author_pseudo: Option<String>,
    author_avatar_email: Option<String>,
) -> Result<CreateBatchRunOutput> {
    let old_run =
        get_run(conn, old_run_id)?.ok_or_else(|| anyhow::anyhow!("Batch run not found"))?;
    if old_run.run_type != "batch" {
        anyhow::bail!("Only batch runs can be retried");
    }
    let qp_id = old_run
        .workflow_id
        .strip_prefix(BATCH_WORKFLOW_PREFIX)
        .ok_or_else(|| anyhow::anyhow!("Batch run is not linked to a Quick Prompt"))?;
    let qp = crate::db::quick_prompts::get_quick_prompt(conn, qp_id)?
        .ok_or_else(|| anyhow::anyhow!("Quick Prompt not found"))?;
    crate::core::repository_resources::ensure_quick_prompt_execution_approved(conn, &qp)
        .map_err(anyhow::Error::msg)?;
    let child_summaries = crate::db::discussions::list_discussions_by_run(conn, old_run_id)?;
    if child_summaries.is_empty() {
        anyhow::bail!("Batch run has no child discussions to retry");
    }

    let project_id = child_summaries[0].project_id.clone();
    let workspace_mode = child_summaries[0].workspace_mode.clone();
    let language = child_summaries[0].language.clone();
    let mut items = Vec::with_capacity(child_summaries.len());
    for summary in child_summaries {
        let discussion = crate::db::discussions::get_discussion(conn, &summary.id)?
            .ok_or_else(|| anyhow::anyhow!("Batch child {} was deleted", summary.id))?;
        let initial = discussion
            .messages
            .iter()
            .find(|message| message.role == MessageRole::User)
            .ok_or_else(|| anyhow::anyhow!("Batch child {} has no user prompt", discussion.id))?;
        let stored_target = crate::db::discussions::list_message_targets(conn, &initial.id)?
            .into_iter()
            .find(|target| {
                matches!(
                    target.kind,
                    MessageTargetKind::Agent | MessageTargetKind::DiscussionAgent
                )
            });
        let agent = stored_target
            .as_ref()
            .map(|target| target.agent_type.clone())
            .unwrap_or_else(|| discussion.agent.clone());
        let tier = stored_target
            .as_ref()
            .and_then(|target| target.tier)
            .unwrap_or(discussion.tier);
        // New compare runs persist MessageTarget rows. Completed historical
        // runs still retain the same connection on their dispatch job, so the
        // fallback keeps those retries ISO too.
        let connection_id = stored_target
            .and_then(|target| target.connection_id)
            .or_else(|| {
                conn.query_row(
                    "SELECT connection_id FROM agent_dispatch_jobs
                     WHERE discussion_id = ?1 AND connection_id IS NOT NULL
                     ORDER BY created_at ASC LIMIT 1",
                    [&discussion.id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()
                .ok()
                .flatten()
                .flatten()
            });
        if agent == AgentType::Custom && connection_id.is_none() {
            anyhow::bail!(
                "Batch child {} uses a custom provider but its connection is unavailable",
                discussion.id
            );
        }
        let model = if let Some(connection_id) = connection_id.as_deref() {
            let connection = crate::db::external_api_connections::get(conn, connection_id)?
                .ok_or_else(|| {
                    anyhow::anyhow!("External API connection {connection_id} no longer exists")
                })?;
            let expected = crate::db::external_api_connections::target_for_connection(&connection);
            if expected.agent_type != agent {
                anyhow::bail!(
                    "External API connection {connection_id} no longer matches its agent type"
                );
            }
            let model = crate::http_transport::connection_tier_model(&connection, tier);
            Some(model.ok_or_else(|| {
                anyhow::anyhow!(
                    "External API connection {} has no model configured for {:?}",
                    connection.display_name,
                    tier
                )
            })?)
        } else {
            None
        };
        items.push(BatchItemInput {
            title: discussion.title,
            prompt: initial.content.clone(),
            agent_override: Some(BatchAgentOverride {
                agent,
                tier,
                connection_id,
                model,
            }),
        });
    }

    let previous_name = old_run.batch_name.unwrap_or_else(|| qp.name.clone());
    let batch_name = if previous_name.trim_start().starts_with('🤝') {
        format!(
            "🤝 Retry · {}",
            previous_name.trim_start().trim_start_matches('🤝').trim()
        )
    } else {
        format!("Retry · {previous_name}")
    };
    create_batch_run(
        conn,
        CreateBatchRunInput {
            quick_prompt: &qp,
            items,
            batch_name: Some(batch_name),
            project_id,
            parent_run_id: None,
            author_pseudo,
            author_avatar_email,
            language,
            workspace_mode,
            chain_prompt_ids: Vec::new(),
            // KT-2209 — the retried children start from the same commit.
            base_branch: batch_base_branch(conn, old_run_id)?,
            chain_batch_items: Vec::new(),
            group_concurrency_limit: None,
        },
    )
}

pub fn insert_workflow(conn: &Connection, wf: &Workflow) -> Result<()> {
    let mut used_step_ids = std::collections::HashSet::new();
    let steps = steps_with_durable_ids(&wf.steps, None, &mut used_step_ids);
    let on_failure = steps_with_durable_ids(&wf.on_failure, None, &mut used_step_ids);
    let (steps, on_failure, shadows) = split_shadows(steps, on_failure)?;
    conn.execute(
        "INSERT INTO workflows (id, name, project_id, trigger_json, steps_json, actions_json,
         safety_json, workspace_config_json, concurrency_limit, enabled, created_at, updated_at, guards, artifacts, on_failure, exec_allowlist, variables, pinned, concurrency_key, project_scope_json, retention_json, refs_json, shadow_json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23)",
        params![
            wf.id,
            wf.name,
            wf.project_id,
            serde_json::to_string(&wf.trigger)?,
            serde_json::to_string(&steps)?,
            serde_json::to_string(&wf.actions)?,
            serde_json::to_string(&wf.safety)?,
            wf.workspace_config.as_ref().map(serde_json::to_string).transpose()?,
            wf.concurrency_limit,
            wf.enabled as i32,
            wf.created_at.to_rfc3339(),
            wf.updated_at.to_rfc3339(),
            wf.guards.as_ref().map(serde_json::to_string).transpose()?,
            if wf.artifacts.is_empty() { None } else { Some(serde_json::to_string(&wf.artifacts)?) },
            if on_failure.is_empty() { None } else { Some(serde_json::to_string(&on_failure)?) },
            if wf.exec_allowlist.is_empty() { None } else { Some(serde_json::to_string(&wf.exec_allowlist)?) },
            // 0.6.0 UX pass — same NULL-vs-empty discipline. Empty
            // variables = no manual launch form. NULL on disk so a
            // `WHERE variables IS NOT NULL` lists only workflows that
            // actually need a launch dialog.
            if wf.variables.is_empty() { None } else { Some(serde_json::to_string(&wf.variables)?) },
            wf.pinned as i32,
            wf.concurrency_key,
            wf.project_scope.as_ref().map(serde_json::to_string).transpose()?,
            wf.retention.as_ref().map(serde_json::to_string).transpose()?,
            refs_column(&wf.refs)?,
            shadows,
        ],
    )?;
    Ok(())
}

/// Returns `false` when the row no longer exists (deleted concurrently) —
/// a TYPED signal, so callers never string-match the error message.
/// Reporting success on 0 rows would silently drop the caller's edit.
pub fn update_workflow(conn: &Connection, wf: &Workflow) -> Result<bool> {
    write_workflow(conn, wf, false)
}

/// An agent's write: whatever `wf.enabled` says, a stored `false` stays
/// `false`, decided in the UPDATE itself so a concurrent disable (a
/// dependency edited meanwhile) cannot be undone by a stale read (KT-1037).
/// The stored retention and shadow stay as well: they are human-only
/// (KT-1100, KT-1449).
pub fn update_workflow_as_agent(conn: &Connection, wf: &Workflow) -> Result<bool> {
    write_workflow(conn, wf, true)
}

/// The full-definition write; every column it sets is in `WRITTEN_COLUMNS`.
pub const UPDATE_WORKFLOW_SQL: &str =
    "UPDATE workflows SET name = ?2, project_id = ?3, trigger_json = ?4, steps_json = ?5,
         actions_json = ?6, safety_json = ?7, workspace_config_json = ?8,
         concurrency_limit = ?9, enabled = CASE WHEN ?20 THEN MIN(enabled, ?10) ELSE ?10 END,
         updated_at = ?11, guards = ?12, artifacts = ?13,
         on_failure = ?14, exec_allowlist = ?15, variables = ?16, pinned = ?17,
         concurrency_key = ?18, project_scope_json = ?19,
         retention_json = CASE WHEN ?20 THEN retention_json ELSE ?21 END,
         refs_json = ?22,
         shadow_json = CASE WHEN ?20 THEN shadow_json ELSE ?23 END
         WHERE id = ?1";

/// Every column `UPDATE_WORKFLOW_SQL` writes (a test keeps the two in sync).
pub const WRITTEN_COLUMNS: &[&str] = &[
    "name",
    "project_id",
    "trigger_json",
    "steps_json",
    "actions_json",
    "safety_json",
    "workspace_config_json",
    "concurrency_limit",
    "enabled",
    "updated_at",
    "guards",
    "artifacts",
    "on_failure",
    "exec_allowlist",
    "variables",
    "pinned",
    "concurrency_key",
    "project_scope_json",
    "retention_json",
    "refs_json",
    "shadow_json",
];

/// The raw stored values of every written column, unparsed, so any change to
/// any of them (even one a lenient parse would hide) compares unequal.
pub fn written_revision(
    conn: &Connection,
    id: &str,
) -> Result<Option<Vec<rusqlite::types::Value>>> {
    let sql = format!(
        "SELECT {} FROM workflows WHERE id = ?1",
        WRITTEN_COLUMNS.join(", ")
    );
    Ok(conn
        .query_row(&sql, params![id], |row| {
            (0..WRITTEN_COLUMNS.len())
                .map(|i| row.get::<_, rusqlite::types::Value>(i))
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .optional()?)
}

fn write_workflow(conn: &Connection, wf: &Workflow, keep_disabled: bool) -> Result<bool> {
    let previous = get_workflow(conn, &wf.id)?;
    let mut used_step_ids = std::collections::HashSet::new();
    let steps = steps_with_durable_ids(
        &wf.steps,
        previous.as_ref().map(|workflow| workflow.steps.as_slice()),
        &mut used_step_ids,
    );
    let on_failure = steps_with_durable_ids(
        &wf.on_failure,
        previous
            .as_ref()
            .map(|workflow| workflow.on_failure.as_slice()),
        &mut used_step_ids,
    );
    let (steps, on_failure, shadows) = split_shadows(steps, on_failure)?;
    let n = conn.execute(
        UPDATE_WORKFLOW_SQL,
        params![
            wf.id,
            wf.name,
            wf.project_id,
            serde_json::to_string(&wf.trigger)?,
            serde_json::to_string(&steps)?,
            serde_json::to_string(&wf.actions)?,
            serde_json::to_string(&wf.safety)?,
            wf.workspace_config
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            wf.concurrency_limit,
            wf.enabled as i32,
            wf.updated_at.to_rfc3339(),
            wf.guards.as_ref().map(serde_json::to_string).transpose()?,
            if wf.artifacts.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&wf.artifacts)?)
            },
            if on_failure.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&on_failure)?)
            },
            if wf.exec_allowlist.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&wf.exec_allowlist)?)
            },
            if wf.variables.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&wf.variables)?)
            },
            wf.pinned as i32,
            wf.concurrency_key,
            wf.project_scope
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            keep_disabled,
            wf.retention
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            refs_column(&wf.refs)?,
            shadows,
        ],
    )?;
    Ok(n > 0)
}

pub fn delete_workflow(conn: &Connection, id: &str) -> Result<()> {
    // KT-1492: what the workflow's trust level approved is taken back in the
    // same transaction (the trigger drops its setting on every path that
    // deletes it).
    crate::db::trust::delete_and_withdraw(conn, "Kronn (the workflow was deleted)", |conn| {
        // KT-1990: the Artifacts made from its runs go with the runs.
        crate::db::step_artifacts::delete(conn, crate::db::step_artifacts::RunScope::Workflow(id))?;
        conn.execute("DELETE FROM workflows WHERE id = ?1", params![id])?;
        Ok(())
    })
}

/// Runs that forbid deleting their workflow: the delete cascades to every run
/// row, so a live, paused or resumable run would lose its row while its runner
/// or worktree is still there (WF-9).
pub fn runs_blocking_workflow_delete(conn: &Connection, workflow_id: &str) -> Result<u32> {
    let live: u32 = conn.query_row(
        "SELECT COUNT(*) FROM workflow_runs
          WHERE workflow_id = ?1
            AND status IN ('Pending', 'Running', 'WaitingApproval', 'WaitingQuota')",
        params![workflow_id],
        |row| row.get(0),
    )?;
    // An interruption blocks only while its worktree is still on disk: one
    // removed since can be neither resumed nor discarded.
    let mut stmt = conn.prepare(
        "SELECT workspace_path FROM workflow_runs
          WHERE workflow_id = ?1 AND status = 'Interrupted' AND workspace_path IS NOT NULL",
    )?;
    let resumable = stmt
        .query_map(params![workflow_id], |row| row.get::<_, String>(0))?
        .filter_map(|path| path.ok())
        .filter(|path| std::path::Path::new(path).exists())
        .count() as u32;
    Ok(live + resumable)
}

// ─── Workflow Runs CRUD ─────────────────────────────────────────────────────

pub fn count_runs(conn: &Connection, workflow_id: &str) -> Result<u32> {
    count_runs_filtered(conn, workflow_id, false)
}

/// [`count_runs`], without the runs that changed nothing when `hide_no_op`.
pub fn count_runs_filtered(conn: &Connection, workflow_id: &str, hide_no_op: bool) -> Result<u32> {
    let count: u32 = conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM workflow_runs WHERE workflow_id = ?1{}",
            no_op_clause(hide_no_op)
        ),
        params![workflow_id],
        |row| row.get(0),
    )?;
    Ok(count)
}

/// KT-1100 — the run list hides runs that changed nothing unless asked.
fn no_op_clause(hide_no_op: bool) -> &'static str {
    if hide_no_op {
        " AND outcome IS NOT 'no_op'"
    } else {
        ""
    }
}

/// Safety cap for the unpaginated `list_runs` — a workflow with thousands of
/// runs (a fast cron) would otherwise load every row into memory on each page
/// open. The UI folds at 10 and paginates; 500 recent runs is far more than any
/// view needs. Callers that truly need everything use `list_runs_paginated`
/// explicitly. (B7, 0.8.11)
/// Since 0.13.0 the listing paths also drop each step's `output`, so this cap
/// bounds row count rather than payload size.
pub const MAX_RUNS_UNPAGINATED: u32 = 500;

pub fn list_runs(conn: &Connection, workflow_id: &str) -> Result<Vec<WorkflowRun>> {
    list_runs_paginated(conn, workflow_id, Some(MAX_RUNS_UNPAGINATED), None)
}

/// True when at least one workflow run is currently `Running` or `Pending`.
///
/// Used by `mcp_scanner::sync_affected_projects` /
/// `sync_global_configs` to back off host-config writes during a live
/// workflow — see TD-20260427-host-sync-workflow-race. The point is to
/// avoid clobbering `~/.claude.json` etc. while an agent we just spawned
/// is reading those files at startup; the next save (or next sync trigger)
/// will catch up once the run finishes.
pub fn has_running_run(conn: &Connection) -> Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM workflow_runs WHERE status IN ('Running', 'Pending')",
        [],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// A parent workflow must retain its worktree while a batch child still owns
/// a dispatch that can read it. This durable query is the lifecycle refcount:
/// it survives process death and covers both queued and running children.
pub fn active_child_dispatch_count(conn: &Connection, parent_run_id: &str) -> Result<u64> {
    let count = conn.query_row(
        "SELECT COUNT(*)
           FROM agent_dispatch_jobs dispatch
           JOIN workflow_runs child ON child.id = dispatch.group_id
          WHERE child.parent_run_id = ?1
            AND child.run_type = 'batch'
            AND dispatch.status IN ('Pending', 'Running')",
        [parent_run_id],
        |row| row.get::<_, i64>(0),
    )?;
    Ok(count.max(0) as u64)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowWorkspaceCleanupCandidate {
    pub run_id: String,
    pub workflow_name: String,
    pub project_path: String,
    pub workspace_path: String,
}

/// Terminal workflow worktrees left behind by an earlier process are safe to
/// purge only when no queued/running child retains read ownership. Interrupted
/// runs are intentionally excluded: they remain manually resumable evidence.
/// KT-2088 — the run-state key of a Failed run that can resume from its failed
/// step (`workflows::failed_resume`), until it is resumed or what it kept
/// expires.
pub const RESUMABLE_FAILURE_STATE_KEY: &str = "__kronn.resumable_failure";

/// KT-2088 — the resumable Failed runs that finished before `cutoff`. An
/// unreadable timestamp parses as "now": never old enough.
pub fn resumable_failures_finished_before(
    conn: &Connection,
    cutoff: DateTime<Utc>,
) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id, finished_at FROM workflow_runs
          WHERE status = 'Failed' AND json_valid(state)
            AND json_extract(state, '$.\"__kronn.resumable_failure\"') IS NOT NULL",
    )?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter(|(_, finished_at)| {
            finished_at
                .as_ref()
                .is_some_and(|at| parse_dt(at.clone()) < cutoff)
        })
        .map(|(id, _)| id)
        .collect())
}

/// KT-2088 — removes `keys` from the state of a run that is still Failed.
/// `false` when it is not (resumed meanwhile).
pub fn remove_failed_run_state_keys(
    conn: &Connection,
    run_id: &str,
    keys: &[&str],
) -> Result<bool> {
    let state: Option<Option<String>> = conn
        .query_row(
            "SELECT state FROM workflow_runs WHERE id = ?1 AND status = 'Failed'",
            [run_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(state) = state else {
        return Ok(false);
    };
    let mut state: std::collections::HashMap<String, String> = state
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    for key in keys {
        state.remove(*key);
    }
    let json = if state.is_empty() {
        None
    } else {
        Some(serde_json::to_string(&state)?)
    };
    Ok(conn.execute(
        "UPDATE workflow_runs SET state = ?2 WHERE id = ?1 AND status = 'Failed'",
        params![run_id, json],
    )? == 1)
}

/// KT-2088 — claims a Failed run for a resume from its failed step only while
/// it still carries `marker`, the failure the request read: a run that failed
/// again since (another step, or the same one) is not claimed.
pub fn claim_failed_run_status(
    conn: &Connection,
    run_id: &str,
    marker: &str,
    state: &std::collections::HashMap<String, String>,
    concurrency_key: Option<&str>,
) -> Result<bool> {
    let state_json = if state.is_empty() {
        None
    } else {
        Some(serde_json::to_string(state)?)
    };
    let n = conn.execute(
        "UPDATE workflow_runs
         SET status = 'Running', finished_at = NULL, state = ?2, concurrency_key = ?3
         WHERE id = ?1 AND status = 'Failed' AND json_valid(state)
           AND json_extract(state, '$.\"__kronn.resumable_failure\"') = ?4",
        params![run_id, state_json, concurrency_key, marker],
    )?;
    Ok(n == 1)
}

/// KT-2088 — the step results of a run its resume just claimed: the failed
/// step's result is the placeholder the resume replays.
pub fn store_claimed_step_results(
    conn: &Connection,
    run_id: &str,
    step_results: &[StepResult],
) -> Result<()> {
    conn.execute(
        "UPDATE workflow_runs SET step_results_json = ?2 WHERE id = ?1 AND status = 'Running'",
        params![run_id, serde_json::to_string(step_results)?],
    )?;
    Ok(())
}

/// KT-2088 — the state of a run still Interrupted: the intent its refused
/// resume recorded, which its view then shows.
pub fn store_interrupted_run_state(
    conn: &Connection,
    run_id: &str,
    state: &std::collections::HashMap<String, String>,
) -> Result<bool> {
    let n = conn.execute(
        "UPDATE workflow_runs SET state = ?2 WHERE id = ?1 AND status = 'Interrupted'",
        params![run_id, serde_json::to_string(state)?],
    )?;
    Ok(n == 1)
}

pub fn terminal_workspace_cleanup_candidates(
    conn: &Connection,
) -> Result<Vec<WorkflowWorkspaceCleanupCandidate>> {
    let mut stmt = conn.prepare(
        "SELECT run.id, workflow.name, project.path, run.workspace_path
           FROM workflow_runs run
           JOIN workflows workflow ON workflow.id = run.workflow_id
           JOIN projects project ON project.id = COALESCE(run.project_id, workflow.project_id)
          WHERE run.workspace_path IS NOT NULL
            AND run.status IN ('Success', 'Partial', 'Failed', 'Cancelled', 'StoppedByGuard')
            -- KT-2088: a Failed run resumable from its failed step keeps it.
            AND NOT (run.status = 'Failed' AND json_valid(run.state)
                     AND json_extract(run.state, '$.\"__kronn.resumable_failure\"') IS NOT NULL)
            AND NOT EXISTS (
                SELECT 1
                  FROM workflow_runs child
                  JOIN agent_dispatch_jobs dispatch ON dispatch.group_id = child.id
                 WHERE child.parent_run_id = run.id
                   AND dispatch.status IN ('Pending', 'Running')
            )
            -- A finished sub-workflow shares its parent's worktree: a parent
            -- still live, paused or resumable keeps it.
            AND NOT EXISTS (
                SELECT 1
                  FROM workflow_runs sharer
                 WHERE sharer.workspace_path = run.workspace_path
                   AND sharer.id <> run.id
                   AND sharer.status NOT IN ('Success', 'Partial', 'Failed', 'Cancelled', 'StoppedByGuard')
            )",
    )?;
    let candidates = stmt
        .query_map([], |row| {
            Ok(WorkflowWorkspaceCleanupCandidate {
                run_id: row.get(0)?,
                workflow_name: row.get(1)?,
                project_path: row.get(2)?,
                workspace_path: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(candidates)
}

/// The checkout of an `Interrupted` run nobody resumed before `cutoff`,
/// attributed to the run that owns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterruptedWorkspaceCandidate {
    pub run_id: String,
    pub workflow_name: String,
    pub project_path: String,
    pub workspace_path: String,
}

const TERMINAL_RUN_STATUSES: [&str; 5] = [
    "Success",
    "Partial",
    "Failed",
    "Cancelled",
    "StoppedByGuard",
];

/// A path is returned only when every run pointing at it is terminal or was
/// interrupted before `cutoff`: a live, paused or recently interrupted sharer
/// (a sub-workflow inherits its parent's worktree) keeps it resumable.
pub fn stale_interrupted_workspace_candidates(
    conn: &Connection,
    cutoff: DateTime<Utc>,
) -> Result<Vec<InterruptedWorkspaceCandidate>> {
    struct Row {
        run_id: String,
        status: String,
        finished_at: Option<String>,
        workflow_name: String,
        project_path: Option<String>,
        top_level: bool,
        read_by_children: bool,
    }
    let mut stmt = conn.prepare(
        "SELECT run.id, run.status, run.finished_at, run.workspace_path, workflow.name,
                project.path, run.parent_run_id IS NULL,
                EXISTS (
                    SELECT 1
                      FROM workflow_runs child
                      JOIN agent_dispatch_jobs dispatch ON dispatch.group_id = child.id
                     WHERE child.parent_run_id = run.id
                       AND dispatch.status IN ('Pending', 'Running')
                )
           FROM workflow_runs run
           JOIN workflows workflow ON workflow.id = run.workflow_id
           LEFT JOIN projects project ON project.id = COALESCE(run.project_id, workflow.project_id)
          WHERE run.workspace_path IS NOT NULL
          ORDER BY run.started_at, run.id",
    )?;
    let mut by_path: std::collections::BTreeMap<String, Vec<Row>> = Default::default();
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(3)?,
            Row {
                run_id: row.get(0)?,
                status: row.get(1)?,
                finished_at: row.get(2)?,
                workflow_name: row.get(4)?,
                project_path: row.get(5)?,
                top_level: row.get(6)?,
                read_by_children: row.get(7)?,
            },
        ))
    })?;
    for row in rows {
        let (path, row) = row?;
        by_path.entry(path).or_default().push(row);
    }

    // An unreadable timestamp parses as "now": never old enough to reclaim.
    let stale = |row: &Row| {
        row.status == "Interrupted"
            && row
                .finished_at
                .as_ref()
                .is_some_and(|at| parse_dt(at.clone()) < cutoff)
    };
    let mut candidates = Vec::new();
    for (workspace_path, rows) in by_path {
        let kept = rows.iter().any(|row| {
            row.read_by_children
                || !(TERMINAL_RUN_STATUSES.contains(&row.status.as_str()) || stale(row))
        });
        if kept {
            continue;
        }
        let Some(owner) = rows
            .iter()
            .filter(|row| stale(row))
            .find(|row| row.top_level)
            .or_else(|| rows.iter().find(|row| stale(row)))
        else {
            continue;
        };
        let Some(project_path) = owner.project_path.clone() else {
            continue;
        };
        candidates.push(InterruptedWorkspaceCandidate {
            run_id: owner.run_id.clone(),
            workflow_name: owner.workflow_name.clone(),
            project_path,
            workspace_path,
        });
    }
    Ok(candidates)
}

/// Append a branch preserved while reclaiming an `Interrupted` run's checkout.
/// `false` when the run is no longer that Interrupted owner (resumed meanwhile).
pub fn record_reclaimed_interrupted_branch(
    conn: &Connection,
    run_id: &str,
    workspace_path: &str,
    branch: &ProducedBranch,
) -> Result<bool> {
    let current: Option<Option<String>> = conn
        .query_row(
            "SELECT produced_branches FROM workflow_runs
              WHERE id = ?1 AND status = 'Interrupted' AND workspace_path = ?2",
            params![run_id, workspace_path],
            |row| row.get(0),
        )
        .optional()?;
    let Some(current) = current else {
        return Ok(false);
    };
    let mut branches: Vec<ProducedBranch> = match current {
        Some(raw) => serde_json::from_str(&raw)?,
        None => Vec::new(),
    };
    if !branches
        .iter()
        .any(|known| known.branch_name == branch.branch_name && known.head_sha == branch.head_sha)
    {
        branches.push(branch.clone());
    }
    Ok(conn.execute(
        "UPDATE workflow_runs SET produced_branches = ?3
          WHERE id = ?1 AND status = 'Interrupted' AND workspace_path = ?2",
        params![run_id, workspace_path, serde_json::to_string(&branches)?],
    )? == 1)
}

pub fn mark_workspace_cleaned(
    conn: &Connection,
    run_id: &str,
    workspace_path: &str,
) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE workflow_runs SET workspace_path = NULL
          WHERE id = ?1 AND workspace_path = ?2
            AND status IN ('Success', 'Partial', 'Failed', 'Cancelled', 'StoppedByGuard')",
        params![run_id, workspace_path],
    )? > 0)
}

/// Clear `workspace_path` on every terminal run that points at a checkout
/// now gone: the owner and the sub-workflow children that shared it. A
/// paused or interrupted sharer keeps the path, as resume evidence.
pub fn forget_removed_workspace(conn: &Connection, workspace_path: &str) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE workflow_runs SET workspace_path = NULL
          WHERE workspace_path = ?1
            AND status IN ('Success', 'Partial', 'Failed', 'Cancelled', 'StoppedByGuard')",
        params![workspace_path],
    )?)
}

pub fn list_runs_paginated(
    conn: &Connection,
    workflow_id: &str,
    limit: Option<u32>,
    offset: Option<u32>,
) -> Result<Vec<WorkflowRun>> {
    list_runs_paginated_visible(conn, workflow_id, limit, offset, None, false)
}

pub fn list_runs_paginated_visible(
    conn: &Connection,
    workflow_id: &str,
    limit: Option<u32>,
    offset: Option<u32>,
    visibility: Option<&RunVisibility>,
    hide_no_op: bool,
) -> Result<Vec<WorkflowRun>> {
    let sql = format!(
        "SELECT {} FROM workflow_runs WHERE workflow_id = ?1{}{}
         ORDER BY started_at DESC{}",
        workflow_run_cols_without_outputs(),
        visible_clause(visibility, 2),
        no_op_clause(hide_no_op),
        match (limit, offset) {
            (Some(l), Some(o)) => format!(" LIMIT {} OFFSET {}", l, o),
            (Some(l), None) => format!(" LIMIT {}", l),
            _ => String::new(),
        }
    );
    let mut stmt = conn.prepare(&sql)?;
    let (project, own) = visibility
        .map(|v| (v.project.clone(), v.own_run.clone()))
        .unwrap_or_default();
    let rows = if visibility.is_some() {
        stmt.query_map(params![workflow_id, project, own], |row| {
            Ok(row_to_run(row))
        })?
        .collect::<Vec<_>>()
    } else {
        stmt.query_map(params![workflow_id], |row| Ok(row_to_run(row)))?
            .collect::<Vec<_>>()
    };

    let mut runs: Vec<WorkflowRun> = rows.into_iter().filter_map(|r| r.ok()).collect();

    enrich_parent_provenance(conn, &mut runs)?;
    Ok(runs)
}

/// The runs whose `state` holds `key` (with `value`, when given), newest
/// first: finds "the last run about this ticket" without reading any output.
pub fn list_runs_by_state(
    conn: &Connection,
    workflow_id: &str,
    key: &str,
    value: Option<&str>,
    limit: u32,
    offset: u32,
) -> Result<Vec<WorkflowRun>> {
    list_runs_by_state_visible(conn, workflow_id, key, value, limit, offset, None)
}

/// The runs a bridge token may see: its project's, or its own run. Applied in
/// SQL, before any filter or page, so hidden runs neither answer a filter nor
/// take a page's place.
#[derive(Debug, Clone, Default)]
pub struct RunVisibility {
    pub project: Option<String>,
    pub own_run: Option<String>,
}

const VISIBLE_RUN_CLAUSE: &str = " AND (project_id = ?{p} OR id = ?{r})";

fn visible_clause(visibility: Option<&RunVisibility>, first: usize) -> String {
    match visibility {
        Some(_) => VISIBLE_RUN_CLAUSE
            .replace("{p}", &first.to_string())
            .replace("{r}", &(first + 1).to_string()),
        None => String::new(),
    }
}

pub fn list_runs_by_state_visible(
    conn: &Connection,
    workflow_id: &str,
    key: &str,
    value: Option<&str>,
    limit: u32,
    offset: u32,
    visibility: Option<&RunVisibility>,
) -> Result<Vec<WorkflowRun>> {
    let sql = format!(
        "SELECT {} FROM workflow_runs WHERE workflow_id = ?1{}
           AND EXISTS (SELECT 1 FROM json_each(workflow_runs.state)
                       WHERE json_each.key = ?2 AND (?3 IS NULL OR json_each.value = ?3))
         ORDER BY started_at DESC LIMIT ?4 OFFSET ?5",
        workflow_run_cols_without_outputs(),
        visible_clause(visibility, 6)
    );
    let mut stmt = conn.prepare(&sql)?;
    let (project, own) = visibility
        .map(|v| (v.project.clone(), v.own_run.clone()))
        .unwrap_or_default();
    let rows = if visibility.is_some() {
        stmt.query_map(
            params![workflow_id, key, value, limit, offset, project, own],
            |row| Ok(row_to_run(row)),
        )?
        .collect::<Vec<_>>()
    } else {
        stmt.query_map(params![workflow_id, key, value, limit, offset], |row| {
            Ok(row_to_run(row))
        })?
        .collect::<Vec<_>>()
    };
    let mut runs: Vec<WorkflowRun> = rows.into_iter().filter_map(|r| r.ok()).collect();
    enrich_parent_provenance(conn, &mut runs)?;
    Ok(runs)
}

/// Return at least `minimum` runs, extending the page through the end of the
/// boundary run's parent group. A workflow invocation that spawned 17 child
/// runs must not look like a 10-child invocation merely because the UI's
/// initial page size is 10.
pub fn list_runs_page_complete_group(
    conn: &Connection,
    workflow_id: &str,
    minimum: u32,
    offset: u32,
) -> Result<Vec<WorkflowRun>> {
    list_runs_page_complete_group_visible(conn, workflow_id, minimum, offset, None, false)
}

pub fn list_runs_page_complete_group_visible(
    conn: &Connection,
    workflow_id: &str,
    minimum: u32,
    offset: u32,
    visibility: Option<&RunVisibility>,
    hide_no_op: bool,
) -> Result<Vec<WorkflowRun>> {
    let mut runs = list_runs_paginated_visible(
        conn,
        workflow_id,
        Some(minimum),
        Some(offset),
        visibility,
        hide_no_op,
    )?;
    let Some(boundary) = runs.last() else {
        return Ok(runs);
    };
    let Some(parent_run_id) = boundary.parent_run_id.clone() else {
        return Ok(runs);
    };
    let boundary_started_at = boundary.started_at;

    let sql = format!(
        "SELECT {} FROM workflow_runs
         WHERE workflow_id = ?1 AND parent_run_id = ?2{}
         ORDER BY started_at DESC",
        workflow_run_cols_without_outputs(),
        visible_clause(visibility, 3)
    );
    let mut stmt = conn.prepare(&sql)?;
    let (project, own) = visibility
        .map(|v| (v.project.clone(), v.own_run.clone()))
        .unwrap_or_default();
    let rows = if visibility.is_some() {
        stmt.query_map(params![workflow_id, parent_run_id, project, own], |row| {
            Ok(row_to_run(row))
        })?
        .collect::<Vec<_>>()
    } else {
        stmt.query_map(params![workflow_id, parent_run_id], |row| {
            Ok(row_to_run(row))
        })?
        .collect::<Vec<_>>()
    };
    let tail: Vec<WorkflowRun> = rows
        .into_iter()
        .filter_map(|run| run.ok())
        .filter(|run| run.started_at <= boundary_started_at)
        .collect();

    let mut seen: std::collections::HashSet<String> =
        runs.iter().map(|run| run.id.clone()).collect();
    runs.extend(tail.into_iter().filter(|run| seen.insert(run.id.clone())));
    runs.sort_by_key(|run| std::cmp::Reverse(run.started_at));
    enrich_parent_provenance(conn, &mut runs)?;
    Ok(runs)
}

/// The run a run comes from: the SubWorkflow/batch parent, else the run whose
/// TriggerWorkflow step launched it.
fn provenance_run_id(run: &WorkflowRun) -> Option<&str> {
    run.parent_run_id
        .as_deref()
        .or(run.triggered_by_run_id.as_deref())
        .filter(|id| !id.is_empty())
}

/// Fill the DERIVED `parent_workflow_id/name` + `parent_run_started_at` fields
/// on any run that has a `parent_run_id`, via a SINGLE batch query (no N+1).
/// Resolves each distinct parent run id → its workflow id/name + start time.
/// A dangling parent (deleted run) simply leaves the fields `None`.
pub fn enrich_parent_provenance(conn: &Connection, runs: &mut [WorkflowRun]) -> Result<()> {
    use std::collections::HashMap;
    // Distinct, non-empty parent ids present in this batch.
    let mut ids: Vec<String> = runs
        .iter()
        .filter_map(provenance_run_id)
        .map(str::to_string)
        .collect();
    ids.sort();
    ids.dedup();
    if ids.is_empty() {
        return Ok(());
    }

    // One query: parent run id → (parent workflow id, name, parent run start).
    let placeholders = ids.iter().map(|_| "?").collect::<Vec<_>>().join(",");
    let sql = format!(
        "SELECT pr.id, w.id, w.name, pr.started_at \
         FROM workflow_runs pr JOIN workflows w ON w.id = pr.workflow_id \
         WHERE pr.id IN ({placeholders})"
    );
    let mut stmt = conn.prepare(&sql)?;
    let params_ref: Vec<&dyn rusqlite::ToSql> =
        ids.iter().map(|s| s as &dyn rusqlite::ToSql).collect();
    let mut map: HashMap<String, (String, String, DateTime<Utc>)> = HashMap::new();
    let rows = stmt.query_map(params_ref.as_slice(), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            parse_dt(row.get::<_, String>(3)?),
        ))
    })?;
    for r in rows.filter_map(|r| r.ok()) {
        map.insert(r.0, (r.1, r.2, r.3));
    }

    for run in runs.iter_mut() {
        if let Some(pid) = provenance_run_id(run) {
            if let Some((wid, wname, started)) = map.get(pid) {
                run.parent_workflow_id = Some(wid.clone());
                run.parent_workflow_name = Some(wname.clone());
                run.parent_run_started_at = Some(*started);
            }
        }
    }
    Ok(())
}

/// Read-time backfill of per-sub-run `tokens` + `duration_ms` on a foreach
/// step's envelope. Runs produced before the writer started embedding those
/// fields (2026-07) have envelopes without them; the data still lives on each
/// child `WorkflowRun` row, so we join it back at read time — same
/// derived-not-persisted pattern as `enrich_parent_provenance`. Cheap: one
/// indexed query on `parent_run_id`, and only when the run carries a foreach
/// step. Idempotent — items the writer already stamped (new runs) keep their
/// authoritative value and are left untouched.
fn backfill_foreach_child_metrics(conn: &Connection, run: &mut WorkflowRun) -> Result<()> {
    let has_foreach = run
        .step_results
        .iter()
        .any(|s| s.output.contains("\"mode\":\"foreach\""));
    if !has_foreach {
        return Ok(());
    }
    let metrics = child_run_metrics(conn, &run.id)?;
    if metrics.is_empty() {
        return Ok(());
    }
    for sr in run.step_results.iter_mut() {
        // Cheap guard: only a foreach step carries the envelope worth rewriting —
        // skip the JSON parse/serialize on every other (often large) step output.
        if !sr.output.contains("\"mode\":\"foreach\"") {
            continue;
        }
        if let Some(patched) = backfill_foreach_output(&sr.output, &metrics) {
            sr.output = patched;
        }
    }
    Ok(())
}

/// child run id → (tokens_used, duration_ms). `duration_ms` is `None` when the
/// child never finished (no `finished_at`) — we surface tokens without faking
/// a duration.
fn child_run_metrics(
    conn: &Connection,
    parent_run_id: &str,
) -> Result<std::collections::HashMap<String, (u64, Option<u64>)>> {
    use std::collections::HashMap;
    let mut stmt = conn.prepare(
        "SELECT id, tokens_used + shadow_tokens_used, started_at, finished_at FROM workflow_runs WHERE parent_run_id = ?1",
    )?;
    let rows = stmt.query_map(params![parent_run_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, i64>(1)? as u64,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut map: HashMap<String, (u64, Option<u64>)> = HashMap::new();
    for r in rows.filter_map(|r| r.ok()) {
        let (id, tokens, started, finished) = r;
        let duration_ms = finished.map(|f| {
            (parse_dt(f) - parse_dt(started.clone()))
                .num_milliseconds()
                .max(0) as u64
        });
        map.insert(id, (tokens, duration_ms));
    }
    Ok(map)
}

/// Pure rewrite: splice `tokens`/`duration_ms` into each foreach item that
/// lacks them, keyed by `child_run_id`. `Some(new_output)` when ≥1 item was
/// enriched; `None` otherwise (not a foreach envelope, nothing missing, or
/// unparseable). Only the inner envelope JSON is re-serialized — the markers,
/// human prefix and `[SIGNAL: …]` lines are preserved by slicing on the FIRST
/// start marker and the LAST end marker, mirroring the frontend parser
/// (`foreach-envelope.ts`) so the nested-marker case (`last_output` embedding a
/// child's own `---END_STEP_OUTPUT---`) is left intact. Marker format is owned
/// by `workflows::step_output_format::format_step_output`.
pub fn backfill_foreach_output(
    output: &str,
    metrics: &std::collections::HashMap<String, (u64, Option<u64>)>,
) -> Option<String> {
    const START: &str = "---STEP_OUTPUT---\n";
    const END: &str = "---END_STEP_OUTPUT---";
    let start = output.find(START)? + START.len();
    let end = output.rfind(END)?;
    if end < start {
        return None;
    }
    let inner = output[start..end].trim_end_matches('\n');
    let mut envelope: serde_json::Value = serde_json::from_str(inner).ok()?;
    let mut changed = false;
    {
        let data = envelope.get_mut("data")?;
        if data.get("mode").and_then(|m| m.as_str()) != Some("foreach") {
            return None;
        }
        let items = data.get_mut("items")?.as_array_mut()?;
        for it in items.iter_mut() {
            // Fill only the fields that are MISSING — never override a value the
            // writer already stamped (new run). Per-field so an item that somehow
            // carries `tokens` but not `duration_ms` (or vice-versa) still gets
            // the missing one backfilled, matching this fn's contract.
            let has_tokens = it.get("tokens").is_some();
            let has_duration = it.get("duration_ms").is_some();
            if has_tokens && has_duration {
                continue;
            }
            let cid = match it.get("child_run_id").and_then(|c| c.as_str()) {
                Some(c) => c.to_string(),
                None => continue,
            };
            if let Some(&(tokens, duration_ms)) = metrics.get(&cid) {
                let obj = it.as_object_mut()?;
                if !has_tokens {
                    obj.insert("tokens".to_string(), serde_json::json!(tokens));
                    changed = true;
                }
                if !has_duration {
                    if let Some(d) = duration_ms {
                        obj.insert("duration_ms".to_string(), serde_json::json!(d));
                        changed = true;
                    }
                }
            }
        }
    }
    if !changed {
        return None;
    }
    let new_inner = serde_json::to_string(&envelope).ok()?;
    let mut out = String::with_capacity(output.len() + 64);
    out.push_str(&output[..start]);
    out.push_str(&new_inner);
    out.push('\n');
    out.push_str(&output[end..]);
    Some(out)
}

/// KT-2209 — the `base_branch` a batch run was launched with, if any: the
/// commit its Isolated children's worktrees start from. Only a batch run's
/// trigger context is read: another run's `base_branch` means something else.
pub fn batch_base_branch(conn: &Connection, run_id: &str) -> Result<Option<String>> {
    // A run that is gone is an error, not "no base": its batch was deleted
    // while a child was being dispatched, and the default branch is not what
    // it asked for.
    let run = get_run(conn, run_id)?
        .ok_or_else(|| anyhow::anyhow!("workflow run {run_id} no longer exists"))?;
    let base = Some(run).and_then(|run| {
        if run.run_type != "batch" {
            return None;
        }
        run.trigger_context?
            .get("base_branch")?
            .as_str()
            .filter(|base| !base.is_empty())
            .map(str::to_owned)
    });
    // Checked again when read back (defence in depth): a stored value that is
    // no branch name never reaches git, and is an error, not a silent default.
    if let Some(base) = &base {
        crate::core::lane_git::check_branch_name(base)
            .map_err(|e| anyhow::anyhow!("the batch's base_branch is invalid: {e}"))?;
    }
    Ok(base)
}

pub fn get_run(conn: &Connection, run_id: &str) -> Result<Option<WorkflowRun>> {
    let sql = format!(
        "SELECT {} FROM workflow_runs WHERE id = ?1",
        WORKFLOW_RUN_COLS
    );
    let mut stmt = conn.prepare(&sql)?;

    let run = stmt
        .query_row(params![run_id], |row| Ok(row_to_run(row)))
        .ok();

    // Enrich provenance so a single run detail also shows "↳ depuis <parent>".
    let mut run = run;
    if let Some(r) = run.as_mut() {
        enrich_parent_provenance(conn, std::slice::from_mut(r))?;
        // Backfill per-sub-run tokens/duration for runs predating the writer
        // embedding them (foreach table columns show real values, not "—").
        backfill_foreach_child_metrics(conn, r)?;
    }
    Ok(run)
}

/// Rank of `run` among its workflow's normal runs, the first being 1: what
/// a lane sampling one run in N counts on.
pub fn normal_run_ordinal(conn: &Connection, run: &WorkflowRun) -> Result<u64> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM workflow_runs
         WHERE workflow_id = ?1 AND started_at <= ?2 AND parent_run_id IS NULL
           AND COALESCE(CASE WHEN json_valid(trigger_context)
                THEN json_extract(trigger_context, '$.__variant__') END, 'normal') = 'normal'",
        params![run.workflow_id, run.started_at.to_rfc3339()],
        |row| row.get(0),
    )?;
    Ok(count.max(1) as u64)
}

pub fn insert_run(conn: &Connection, run: &WorkflowRun) -> Result<()> {
    let heaviest = crate::models::heaviest_output(&run.step_results);
    conn.execute(
        "INSERT INTO workflow_runs (id, workflow_id, status, trigger_context,
         step_results_json, tokens_used, workspace_path, started_at, finished_at,
         run_type, batch_total, batch_completed, batch_failed, batch_name, parent_run_id, state,
         produced_branches, batch_no_response, concurrency_key, triggered_by_run_id, project_id,
         heaviest_output_bytes, heaviest_output_step)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21,
                 ?22, ?23)",
        params![
            run.id,
            run.workflow_id,
            run_status_str(&run.status),
            run.trigger_context
                .as_ref()
                .map(serde_json::to_string)
                .transpose()?,
            serde_json::to_string(&run.step_results)?,
            run.tokens_used as i64,
            run.workspace_path,
            run.started_at.to_rfc3339(),
            run.finished_at.map(|d| d.to_rfc3339()),
            run.run_type,
            run.batch_total as i64,
            run.batch_completed as i64,
            run.batch_failed as i64,
            run.batch_name,
            run.parent_run_id,
            // Empty map → NULL (lets a `WHERE state IS NOT NULL` query
            // surface only runs that actually carried state).
            if run.state.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&run.state)?)
            },
            if run.produced_branches.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&run.produced_branches)?)
            },
            run.batch_no_response as i64,
            run.concurrency_key,
            run.triggered_by_run_id,
            run.project_id,
            heaviest.0 as i64,
            heaviest.1,
        ],
    )?;
    crate::db::shared_runs::sync_workflow(conn, run)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchChildOutcome {
    Success,
    Failed,
    NoResponse,
}

/// Atomically increment batch_completed or batch_failed on a batch run, and
/// mark the run as Success/Partial/Failed when all children are accounted for.
/// Returns the updated run if the transition happened (either progress tick
/// or final completion), so the caller can broadcast the right WS event.
pub fn increment_batch_progress(
    conn: &Connection,
    run_id: &str,
    child_succeeded: bool,
) -> Result<Option<WorkflowRun>> {
    increment_batch_progress_with_outcome(
        conn,
        run_id,
        if child_succeeded {
            BatchChildOutcome::Success
        } else {
            BatchChildOutcome::Failed
        },
    )
}

pub fn increment_batch_progress_with_outcome(
    conn: &Connection,
    run_id: &str,
    outcome: BatchChildOutcome,
) -> Result<Option<WorkflowRun>> {
    let (update, counter) = match outcome {
        BatchChildOutcome::Success => (
            "UPDATE workflow_runs SET batch_completed = batch_completed + 1
             WHERE id = ?1 AND run_type = 'batch' AND status = 'Running'",
            "batch_completed",
        ),
        BatchChildOutcome::Failed => (
            "UPDATE workflow_runs SET batch_failed = batch_failed + 1
             WHERE id = ?1 AND run_type = 'batch' AND status = 'Running'",
            "batch_failed",
        ),
        BatchChildOutcome::NoResponse => (
            "UPDATE workflow_runs
             SET batch_failed = batch_failed + 1,
                 batch_no_response = batch_no_response + 1
             WHERE id = ?1 AND run_type = 'batch' AND status = 'Running'",
            "batch_failed+batch_no_response",
        ),
    };
    // Counters are part of the terminal state (waiters/UI read them): a late
    // child must not advance a batch already Cancelled/Interrupted.
    let bumped = conn.execute(update, params![run_id])?;
    if bumped == 0 {
        // A′ observability — a frozen counter means a child completed after
        // the batch left Running (late finisher post-cancel/terminal).
        tracing::warn!(
            target: "kronn::invariant",
            run_id = %run_id, counter = %counter,
            "batch progress bump blocked — batch no longer Running"
        );
        return Ok(None);
    }

    // Re-read the run to check if we've reached batch_total.
    let Some(mut run) = get_run(conn, run_id)? else {
        return Ok(None);
    };
    if run.run_type != "batch" {
        return Ok(None);
    }

    let done = run.batch_completed + run.batch_failed;
    if done >= run.batch_total && run.status == RunStatus::Running {
        // A useful partial result is still degraded: reporting Success here
        // hid failed and silent agents in real Compare runs.
        let final_status = if run.batch_failed == 0 {
            RunStatus::Success
        } else if run.batch_completed > 0 {
            RunStatus::Partial
        } else {
            RunStatus::Failed
        };
        let finished = chrono::Utc::now();
        conn.execute(
            "UPDATE workflow_runs SET status = ?2, finished_at = ?3              WHERE id = ?1 AND status = 'Running'",
            params![run_id, run_status_str(&final_status), finished.to_rfc3339()],
        )?;
        run.status = final_status;
        run.finished_at = Some(finished);
    }

    Ok(Some(run))
}

/// 2026-06-10 (audit P1, TOCTOU) — atomic claim of a gate decision. Flips a
/// run from `WaitingApproval` to `new_status` ONLY if it is still waiting,
/// and reports whether THIS caller won. Two concurrent `decide_run`s (a
/// double-click, or a human racing the auto-approve timer) used to both
/// pass the read-then-check and spawn two concurrent `resume_run`s on the
/// same run; the conditional UPDATE makes exactly one of them win.
/// Atomic status claim: flips `from_status` → `new_status` iff the row still
/// holds `from_status`. Exactly ONE concurrent caller wins (TOCTOU-free).
/// The only sanctioned way OUT of `WaitingApproval` (gate decide) and
/// `Interrupted` (manual resume) — ordinary snapshots can't touch those.
/// Atomically merge ONE key into a run's durable `state` map, guarded by
/// status (A2). Unlike a full `update_run_progress` snapshot, this can't
/// clobber concurrent fields and can't move the run's status — it only lands
/// while the row still holds one of `allowed` (read+merge+write under the
/// single shared connection; the UPDATE re-checks the observed status).
/// Returns `false` when the run is gone or its status changed hands.
pub fn set_run_state_key(
    conn: &Connection,
    run_id: &str,
    key: &str,
    value: &str,
    allowed: &[RunStatus],
) -> Result<bool> {
    let row: Option<(Option<String>, String)> = conn
        .query_row(
            "SELECT state, status FROM workflow_runs WHERE id = ?1",
            params![run_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((state_json, status_s)) = row else {
        return Ok(false);
    };
    let status = parse_run_status(&status_s);
    if !allowed.contains(&status) {
        return Ok(false);
    }
    let mut map: std::collections::HashMap<String, String> = state_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    map.insert(key.to_string(), value.to_string());
    let n = conn.execute(
        "UPDATE workflow_runs SET state = ?2 WHERE id = ?1 AND status = ?3",
        params![run_id, serde_json::to_string(&map)?, status_s],
    )?;
    Ok(n == 1)
}

/// A2 — append one entry to the versioned foreach done-set
/// (`__kronn.foreach_done.<step>` → `{"v":1,"items":[…]}`), only while the
/// parent is still `Running`. One connection borrow = atomic read+append+write.
pub fn append_foreach_done(
    conn: &Connection,
    run_id: &str,
    step_name: &str,
    entry: serde_json::Value,
) -> Result<bool> {
    let key = format!("__kronn.foreach_done.{step_name}");
    let cur: Option<Option<String>> = conn
        .query_row(
            "SELECT state FROM workflow_runs WHERE id = ?1",
            params![run_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(state_json) = cur else {
        return Ok(false);
    };
    let map: std::collections::HashMap<String, String> = state_json
        .as_deref()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_default();
    let mut doc: serde_json::Value = map
        .get(&key)
        .and_then(|v| serde_json::from_str(v).ok())
        .unwrap_or_else(|| serde_json::json!({"v": 1, "items": []}));
    if let Some(items) = doc.get_mut("items").and_then(|i| i.as_array_mut()) {
        items.push(entry);
    }
    set_run_state_key(conn, run_id, &key, &doc.to_string(), &[RunStatus::Running])
}

/// A2 — item ids of this parent's `Success` sub-workflow children (read off
/// `trigger_context.__subwf_item_id__`). Resume reconciliation source #2:
/// a child that finished right before the crash counts as done even when the
/// parent died before writing its done-set entry.
pub fn successful_child_item_ids(
    conn: &Connection,
    parent_run_id: &str,
) -> Result<std::collections::HashSet<String>> {
    let mut stmt = conn.prepare(
        "SELECT trigger_context FROM workflow_runs
         WHERE parent_run_id = ?1 AND run_type = 'subworkflow' AND status = 'Success'",
    )?;
    let rows = stmt.query_map(params![parent_run_id], |r| r.get::<_, Option<String>>(0))?;
    let mut ids = std::collections::HashSet::new();
    for row in rows {
        if let Some(id) = row?
            .as_deref()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
            .and_then(|v| {
                v.get("__subwf_item_id__")
                    .and_then(|i| i.as_str())
                    .map(String::from)
            })
            .filter(|i| !i.is_empty())
        {
            ids.insert(id);
        }
    }
    Ok(ids)
}

/// Child sub-workflow rows for one parent, newest first.
///
/// Resume uses the persisted `trigger_context.__subwf_item__` cursor to match
/// a child back to its foreach item even when the item has no explicit `id`
/// (PR payloads commonly expose `number` instead).
pub fn subworkflow_children(conn: &Connection, parent_run_id: &str) -> Result<Vec<WorkflowRun>> {
    let sql = format!(
        "SELECT {} FROM workflow_runs
         WHERE parent_run_id = ?1 AND run_type = 'subworkflow'
         ORDER BY started_at DESC",
        WORKFLOW_RUN_COLS
    );
    let mut stmt = conn.prepare(&sql)?;
    let runs = stmt
        .query_map(params![parent_run_id], |row| Ok(row_to_run(row)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(runs)
}

/// KT-1046 — raises the tree's durable LLM-call count, never lowers it, so a
/// late or concurrent writer holding an older total cannot erase a newer one.
pub fn raise_tree_llm_calls(conn: &Connection, root_run_id: &str, total: u32) -> Result<()> {
    conn.execute(
        "UPDATE workflow_runs SET tree_llm_calls = MAX(tree_llm_calls, ?2) WHERE id = ?1",
        params![root_run_id, total],
    )?;
    Ok(())
}

/// Takes back one call recorded before a provider refused it for quota: a
/// relative step down, so a concurrent raise is never erased.
pub fn release_tree_llm_call(conn: &Connection, root_run_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE workflow_runs SET tree_llm_calls = MAX(tree_llm_calls - 1, 0) WHERE id = ?1",
        params![root_run_id],
    )?;
    Ok(())
}

/// The LLM calls the root run's tree has durably recorded (0 when unknown).
pub fn tree_llm_calls(conn: &Connection, root_run_id: &str) -> Result<u32> {
    Ok(conn
        .query_row(
            "SELECT tree_llm_calls FROM workflow_runs WHERE id = ?1",
            params![root_run_id],
            |r| r.get::<_, u32>(0),
        )
        .optional()?
        .unwrap_or(0))
}

/// LLM calls recorded in the step history of every sub-workflow descendant of
/// `root_run_id`: the rebuild source for runs from before `tree_llm_calls`.
pub fn descendant_llm_calls_from_history(conn: &Connection, root_run_id: &str) -> Result<u32> {
    let mut total = 0u32;
    let mut pending = vec![root_run_id.to_string()];
    while let Some(parent) = pending.pop() {
        for child in subworkflow_children(conn, &parent)? {
            total += child
                .step_results
                .iter()
                .filter(|r| {
                    matches!(r.step_kind.as_deref(), Some("Agent" | "BatchQuickPrompt"))
                        && !matches!(
                            r.status,
                            RunStatus::WaitingQuota | RunStatus::Running | RunStatus::Pending
                        )
                })
                .count() as u32;
            pending.push(child.id);
        }
    }
    Ok(total)
}

pub fn claim_run_status(
    conn: &Connection,
    run_id: &str,
    from_status: &RunStatus,
    new_status: &RunStatus,
) -> Result<bool> {
    let n = conn.execute(
        "UPDATE workflow_runs SET status = ?3 WHERE id = ?1 AND status = ?2",
        params![
            run_id,
            run_status_str(from_status),
            run_status_str(new_status)
        ],
    )?;
    Ok(n == 1)
}

/// Atomic `Interrupted`/`WaitingQuota` → `Running` claim that also persists the caller's
/// updated durable state and clears the old interruption timestamp.
/// `concurrency_key` is written with the claim: a run interrupted before its
/// key was rendered (an older version stored none) resumes under its real key.
pub fn claim_paused_run_status(
    conn: &Connection,
    run_id: &str,
    from_status: &RunStatus,
    quota_wait: Option<(usize, Option<&str>)>,
    state: &std::collections::HashMap<String, String>,
    concurrency_key: Option<&str>,
) -> Result<bool> {
    if *from_status == RunStatus::WaitingQuota {
        // A quota claim names the wait it read: a stale copy cannot claim a
        // newer wait and write its old state over it.
        let Some((step_index, wait_id)) = quota_wait else {
            return Ok(false);
        };
        let state_json = if state.is_empty() {
            None
        } else {
            Some(serde_json::to_string(state)?)
        };
        let n = conn.execute(
            &format!(
                "UPDATE workflow_runs
                 SET status = 'Running', finished_at = NULL, state = ?2, concurrency_key = ?3
                 WHERE id = ?1 AND {}",
                quota_wait_guard(step_index, 4)
            ),
            params![run_id, state_json, concurrency_key, wait_id],
        )?;
        return Ok(n == 1);
    }
    let state_json = if state.is_empty() {
        None
    } else {
        Some(serde_json::to_string(state)?)
    };
    let n = conn.execute(
        "UPDATE workflow_runs
         SET status = 'Running', finished_at = NULL, state = ?2, concurrency_key = ?3
         WHERE id = ?1 AND status = ?4",
        params![
            run_id,
            state_json,
            concurrency_key,
            run_status_str(from_status)
        ],
    )?;
    Ok(n == 1)
}

/// KT-811 — the SQL guard naming one quota wait: the run still waits, its
/// trailing step is `step_index` and carries wait `?wait_id` (NULL for a wait
/// recorded without an id).
fn quota_wait_guard(step_index: usize, wait_param: usize) -> String {
    format!(
        "status = 'WaitingQuota' AND json_array_length(step_results_json) = {len} \
         AND json_extract(step_results_json, '$[{step_index}].quota_wait.id') IS ?{wait_param}",
        len = step_index + 1
    )
}

/// KT-811 — parks the quota wait `wait_id` of a run, compare-and-set: only the
/// wait and park fields change, and only while the run still holds that wait.
pub fn park_quota_wait(
    conn: &Connection,
    run_id: &str,
    step_index: usize,
    wait_id: Option<&str>,
    reason: crate::models::QuotaParkReason,
    detail: &str,
) -> Result<bool> {
    let reason = serde_json::to_value(reason)?
        .as_str()
        .unwrap_or_default()
        .to_string();
    let path = format!("$[{step_index}].quota_wait");
    let n = conn.execute(
        &format!(
            "UPDATE workflow_runs
             SET step_results_json = json_set(
                 json_remove(step_results_json, '{path}.wake_at'),
                 '{path}.parked', ?3, '{path}.detail', ?4)
             WHERE id = ?1 AND {}",
            quota_wait_guard(step_index, 2)
        ),
        params![run_id, wait_id, reason, detail],
    )?;
    if n == 1 {
        if let Some(run) = get_run(conn, run_id)? {
            crate::db::shared_runs::sync_workflow(conn, &run)?;
        }
    }
    Ok(n == 1)
}

/// KT-1562 — schedules the wake of a wait an older engine parked
/// `after_deadline`. Compare-and-set on that same wait, like a park.
pub fn reschedule_after_deadline_wait(
    conn: &Connection,
    run_id: &str,
    step_index: usize,
    wait_id: Option<&str>,
    wake_at: chrono::DateTime<Utc>,
) -> Result<bool> {
    let wake_at = serde_json::to_value(wake_at)?
        .as_str()
        .unwrap_or_default()
        .to_string();
    let path = format!("$[{step_index}].quota_wait");
    let n = conn.execute(
        &format!(
            "UPDATE workflow_runs
             SET step_results_json = json_set(
                 json_remove(step_results_json, '{path}.parked', '{path}.detail'),
                 '{path}.wake_at', ?3)
             WHERE id = ?1 AND {}
               AND json_extract(step_results_json, '{path}.parked') = 'after_deadline'",
            quota_wait_guard(step_index, 2)
        ),
        params![run_id, wait_id, wake_at],
    )?;
    if n == 1 {
        if let Some(run) = get_run(conn, run_id)? {
            crate::db::shared_runs::sync_workflow(conn, &run)?;
        }
    }
    Ok(n == 1)
}

/// KT-1556 — fails a quota-waiting child once its parent has ended, CAS on
/// the wait: only the parent resumes a child, so an ended parent never will.
pub fn fail_orphaned_quota_wait(
    conn: &Connection,
    run_id: &str,
    step_index: usize,
    wait_id: Option<&str>,
) -> Result<bool> {
    let path = format!("$[{step_index}]");
    let n = conn.execute(
        &format!(
            "UPDATE workflow_runs
             SET status = 'Failed', finished_at = ?3,
                 step_results_json = json_set(
                     json_remove(step_results_json, '{path}.quota_wait.wake_at'),
                     '{path}.status', 'Failed',
                     '{path}.quota_wait.parked', 'not_resumable',
                     '{path}.quota_wait.detail', 'its parent run ended while it waited')
             WHERE id = ?1 AND {}
               AND NOT EXISTS (
                   SELECT 1 FROM workflow_runs parent
                   WHERE parent.id = workflow_runs.parent_run_id
                     AND parent.status IN
                         ('Pending', 'Running', 'WaitingApproval', 'WaitingQuota', 'Interrupted'))",
            quota_wait_guard(step_index, 2)
        ),
        params![run_id, wait_id, Utc::now().to_rfc3339()],
    )?;
    if n == 1 {
        if let Some(run) = get_run(conn, run_id)? {
            crate::db::shared_runs::sync_workflow(conn, &run)?;
        }
    }
    Ok(n == 1)
}

/// KT-811 — runs parked on a provider quota, oldest first.
pub fn list_quota_waiting_runs(conn: &Connection) -> Result<Vec<WorkflowRun>> {
    let sql = format!(
        "SELECT {} FROM workflow_runs WHERE status = 'WaitingQuota' ORDER BY started_at ASC",
        WORKFLOW_RUN_COLS
    );
    let mut stmt = conn.prepare(&sql)?;
    let runs = stmt
        .query_map([], |row| Ok(row_to_run(row)))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(runs)
}

/// Replaces the launch context of a run still parked on a provider quota
/// (KT-1657: the agent choice of its refused step). `false` when the run
/// resumed, finished or went away since it was read.
pub fn set_quota_waiting_trigger_context(
    conn: &Connection,
    run_id: &str,
    trigger_context: &serde_json::Value,
) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE workflow_runs SET trigger_context = ?1 WHERE id = ?2 AND status = 'WaitingQuota'",
        params![trigger_context.to_string(), run_id],
    )?;
    Ok(changed > 0)
}

pub fn claim_waiting_run(conn: &Connection, run_id: &str, new_status: &RunStatus) -> Result<bool> {
    claim_run_status(conn, run_id, &RunStatus::WaitingApproval, new_status)
}

pub fn update_run(conn: &Connection, run: &WorkflowRun) -> Result<()> {
    // Same Cancelled-stickiness semantics; callers of this convenience
    // wrapper don't act on the raced-cancel signal.
    update_run_progress(conn, RunProgressSnapshot::from_run(run))?;
    crate::db::shared_runs::sync_workflow(conn, run)
}

/// Lightweight snapshot of a WorkflowRun for progress updates.
/// Avoids cloning the entire WorkflowRun (trigger_context, etc.) on every step.
pub struct RunProgressSnapshot {
    pub id: String,
    pub status: RunStatus,
    pub step_results: Vec<StepResult>,
    pub tokens_used: u64,
    pub workspace_path: Option<String>,
    pub finished_at: Option<DateTime<Utc>>,
    /// 0.7.0 Phase 6 — durable state map. Persisted on every progress
    /// write so a daemon crash mid-run doesn't lose accumulated counters.
    pub state: ::std::collections::HashMap<String, String>,
    /// 0.7.0 — branches preserved during worktree cleanup. Cleared
    /// every snapshot — the runner re-sets it (typically once at the
    /// terminal write) so we don't accumulate duplicates across writes.
    pub produced_branches: Vec<crate::models::ProducedBranch>,
}

impl RunProgressSnapshot {
    pub fn from_run(run: &WorkflowRun) -> Self {
        Self {
            id: run.id.clone(),
            status: run.status.clone(),
            step_results: run.step_results.clone(),
            tokens_used: run.tokens_used,
            workspace_path: run.workspace_path.clone(),
            finished_at: run.finished_at,
            state: run.state.clone(),
            produced_branches: run.produced_branches.clone(),
        }
    }
}

/// Returns `false` when the row was NOT updated — it no longer exists, or the
/// state-machine guard blocked the write.
///
/// Guard (0.8.11 A1): a progress snapshot may only land when the row is
/// `Pending`/`Running`, or when it rewrites the SAME status (idempotence).
/// Every terminal status is sticky (a zombie runner's late snapshot could
/// resurrect `Cancelled`/`Interrupted`/`Failed`/`Success`), and
/// `WaitingApproval` only leaves via the claim family (`claim_run_status`),
/// never via an ordinary snapshot. Runner sites treat `false` as "the run
/// changed hands beneath us" and stop.
pub fn update_run_progress(conn: &Connection, mut snap: RunProgressSnapshot) -> Result<bool> {
    // KT-2142 — a run that can no longer resume stores bounded outputs; a
    // paused or interrupted one keeps them whole, its resume replays them,
    // and so does a Failed run resumable from its failed step (KT-2088).
    if snap.status.is_terminal()
        && snap.status != RunStatus::Interrupted
        && !snap.state.contains_key(RESUMABLE_FAILURE_STATE_KEY)
    {
        crate::models::cap_step_outputs(
            &mut snap.step_results,
            crate::core::disk_usage::step_output_max_bytes(),
        );
    }
    let new_status = run_status_str(&snap.status);
    let heaviest = crate::models::heaviest_output(&snap.step_results);
    let affected = conn.execute(
        "UPDATE workflow_runs SET status = ?2, step_results_json = ?3,
         tokens_used = ?4, workspace_path = ?5, finished_at = ?6, state = ?7,
         produced_branches = ?8, heaviest_output_bytes = ?9, heaviest_output_step = ?10
         WHERE id = ?1 AND (status = ?2 OR status IN ('Pending', 'Running'))",
        params![
            snap.id,
            new_status,
            serde_json::to_string(&snap.step_results)?,
            snap.tokens_used as i64,
            snap.workspace_path,
            snap.finished_at.map(|d| d.to_rfc3339()),
            if snap.state.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&snap.state)?)
            },
            if snap.produced_branches.is_empty() {
                None
            } else {
                Some(serde_json::to_string(&snap.produced_branches)?)
            },
            heaviest.0 as i64,
            heaviest.1,
        ],
    )?;
    if affected == 0 {
        // A′ observability — a blocked write is either the stickiness guard
        // doing its job (late runner write racing a Cancel) or a genuinely
        // impossible transition; both must be visible, not silent.
        let held: Option<String> = conn
            .query_row(
                "SELECT status FROM workflow_runs WHERE id = ?1",
                params![snap.id],
                |r| r.get(0),
            )
            .optional()?;
        match held {
            Some(held) => tracing::warn!(
                target: "kronn::invariant",
                run_id = %snap.id, held = %held, attempted = %new_status,
                "run progress write blocked by status guard"
            ),
            None => tracing::warn!(
                target: "kronn::invariant",
                run_id = %snap.id, attempted = %new_status,
                "run progress write targets a missing run row"
            ),
        }
    } else if let Some(run) = get_run(conn, &snap.id)? {
        crate::db::shared_runs::sync_workflow(conn, &run)?;
    }
    Ok(affected > 0)
}

/// Record the latest activity on the in-flight result at `step_index`.
///
/// Written beside the runner's own snapshots, so it lands only while that
/// result is still the running `step_name`: once the runner stores the
/// terminal result, a late write matches nothing. Returns whether it landed.
pub fn set_in_flight_step_activity(
    conn: &Connection,
    run_id: &str,
    step_index: usize,
    step_name: &str,
    activity: &AgentActivity,
) -> Result<bool> {
    let path = format!("$[{step_index}]");
    let affected = conn.execute(
        "UPDATE workflow_runs
         SET step_results_json = json_set(step_results_json, ?3 || '.last_activity', json(?4))
         WHERE id = ?1 AND status = 'Running'
           AND json_valid(step_results_json)
           AND json_extract(step_results_json, ?3 || '.status') = 'Running'
           AND json_extract(step_results_json, ?3 || '.step_name') = ?2",
        params![run_id, step_name, path, serde_json::to_string(activity)?],
    )?;
    Ok(affected > 0)
}

/// Delete a single run, with the Artifacts a person made from its executions
/// (KT-1990). Returns how many Artifacts went with it.
pub fn delete_run(conn: &Connection, run_id: &str) -> Result<usize> {
    use crate::db::step_artifacts::{self, RunScope};
    in_transaction(conn, |conn| {
        let artifacts = step_artifacts::delete(conn, RunScope::Run(run_id))?;
        conn.execute("DELETE FROM workflow_runs WHERE id = ?1", params![run_id])?;
        Ok(artifacts)
    })
}

/// Delete all runs for a workflow, with the Artifacts made from them
/// (KT-1990). Returns how many Artifacts went with them.
pub fn delete_all_runs(conn: &Connection, workflow_id: &str) -> Result<usize> {
    use crate::db::step_artifacts::{self, RunScope};
    in_transaction(conn, |conn| {
        let artifacts = step_artifacts::delete(conn, RunScope::Workflow(workflow_id))?;
        conn.execute(
            "DELETE FROM workflow_runs WHERE workflow_id = ?1",
            params![workflow_id],
        )?;
        Ok(artifacts)
    })
}

/// `work` in one transaction: the caller's when it holds one, else its own.
fn in_transaction<T>(conn: &Connection, work: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
    if !conn.is_autocommit() {
        return work(conn);
    }
    let tx = conn.unchecked_transaction()?;
    let out = work(&tx)?;
    tx.commit()?;
    Ok(out)
}

/// The latest run of every workflow, as the five fields the workflow list
/// shows. Answered from `idx_workflow_runs_summary` alone: every column read
/// here is stored after the step results, so touching the table would walk
/// each run's payload pages.
pub const LAST_RUN_SUMMARIES_SQL: &str = "SELECT wr.workflow_id, wr.id, wr.status, wr.started_at,
            wr.finished_at, wr.tokens_used + wr.shadow_tokens_used, wr.heaviest_output_bytes,
            wr.heaviest_output_step
     FROM workflow_runs wr
     INNER JOIN (
         SELECT workflow_id, MAX(started_at) AS max_started
         FROM workflow_runs GROUP BY workflow_id
     ) latest ON wr.workflow_id = latest.workflow_id AND wr.started_at = latest.max_started";

/// The same summaries restricted to what a bridge token sees: its project's
/// runs (`?1`) and its own run (`?2`).
pub const LAST_RUN_SUMMARIES_VISIBLE_SQL: &str =
    "SELECT wr.workflow_id, wr.id, wr.status, wr.started_at,
            wr.finished_at, wr.tokens_used + wr.shadow_tokens_used, wr.heaviest_output_bytes,
            wr.heaviest_output_step
     FROM workflow_runs wr
     INNER JOIN (
         SELECT workflow_id, MAX(started_at) AS max_started
         FROM workflow_runs WHERE (project_id = ?1 OR id = ?2) GROUP BY workflow_id
     ) latest ON wr.workflow_id = latest.workflow_id AND wr.started_at = latest.max_started
     WHERE (wr.project_id = ?1 OR wr.id = ?2)";

/// Batch-load the last run summary of every workflow in one query (no N+1).
pub fn get_last_run_summaries(
    conn: &Connection,
) -> Result<std::collections::HashMap<String, crate::models::WorkflowRunSummary>> {
    get_last_run_summaries_visible(conn, None)
}

/// The last run of every workflow among the runs `visibility` admits.
pub fn get_last_run_summaries_visible(
    conn: &Connection,
    visibility: Option<&RunVisibility>,
) -> Result<std::collections::HashMap<String, crate::models::WorkflowRunSummary>> {
    let sql = match visibility {
        None => LAST_RUN_SUMMARIES_SQL.to_string(),
        Some(_) => LAST_RUN_SUMMARIES_VISIBLE_SQL.to_string(),
    };
    let (project, own) = visibility
        .map(|v| (v.project.clone(), v.own_run.clone()))
        .unwrap_or_default();
    let mut stmt = conn.prepare(&sql)?;
    let bound: Vec<Option<String>> = if visibility.is_some() {
        vec![project, own]
    } else {
        Vec::new()
    };
    let rows = stmt.query_map(rusqlite::params_from_iter(bound.iter()), |row| {
        let status: String = row.get(2)?;
        Ok((
            row.get::<_, String>(0)?,
            crate::models::WorkflowRunSummary {
                id: row.get(1)?,
                status: parse_run_status(&status),
                started_at: parse_dt(row.get::<_, String>(3)?),
                finished_at: row.get::<_, Option<String>>(4)?.map(parse_dt),
                tokens_used: row.get::<_, i64>(5)?.max(0) as u64,
                heaviest_output_bytes: Some(row.get::<_, i64>(6)?.max(0) as u64),
                heaviest_output_step: row.get(7)?,
            },
        ))
    })?;
    let mut map = std::collections::HashMap::new();
    for row in rows {
        let (workflow_id, summary) = row?;
        map.insert(workflow_id, summary);
    }
    Ok(map)
}

pub fn get_last_run(conn: &Connection, workflow_id: &str) -> Result<Option<WorkflowRun>> {
    let sql = format!(
        "SELECT {} FROM workflow_runs WHERE workflow_id = ?1 ORDER BY started_at DESC LIMIT 1",
        WORKFLOW_RUN_COLS
    );
    let mut stmt = conn.prepare(&sql)?;

    let run = stmt
        .query_row(params![workflow_id], |row| Ok(row_to_run(row)))
        .ok();

    Ok(run)
}

/// Count active runs for a workflow (for concurrency limiting). A run paused
/// on a gate holds its slot: approving it must not put the workflow over its
/// limit.
pub fn count_active_runs(conn: &Connection, workflow_id: &str) -> Result<u32> {
    count_admitted_runs(conn, workflow_id, None, None, None)
}

/// Runs holding a concurrency slot, optionally in one key bucket
/// (`Some(None)` = the empty key), in one project (`Some(None)` = runs
/// without one) and without `exclude_run_id`.
pub fn count_admitted_runs(
    conn: &Connection,
    workflow_id: &str,
    key: Option<Option<&str>>,
    exclude_run_id: Option<&str>,
    project: Option<Option<&str>>,
) -> Result<u32> {
    let count: u32 = conn.query_row(
        &format!("SELECT COUNT(*) FROM workflow_runs WHERE {ADMITTED_RUNS_WHERE}"),
        params![
            workflow_id,
            key.is_some() as i64,
            key.flatten(),
            exclude_run_id,
            project.is_some() as i64,
            project.flatten(),
        ],
        |row| row.get(0),
    )?;
    Ok(count)
}

/// The runs [`count_admitted_runs`] counts, oldest first: what a refused
/// launch is blocked by (KT-1657).
pub fn list_admitted_runs(
    conn: &Connection,
    workflow_id: &str,
    key: Option<Option<&str>>,
    exclude_run_id: Option<&str>,
    project: Option<Option<&str>>,
) -> Result<Vec<WorkflowRun>> {
    let sql = format!(
        "SELECT {WORKFLOW_RUN_COLS} FROM workflow_runs WHERE {ADMITTED_RUNS_WHERE} ORDER BY started_at ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let runs = stmt
        .query_map(
            params![
                workflow_id,
                key.is_some() as i64,
                key.flatten(),
                exclude_run_id,
                project.is_some() as i64,
                project.flatten(),
            ],
            |row| Ok(row_to_run(row)),
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(runs)
}

/// Runs holding a concurrency slot. Parameters: workflow, key filter on/off,
/// key, excluded run, project filter on/off, project.
const ADMITTED_RUNS_WHERE: &str = "workflow_id = ?1
            AND status IN ('Pending', 'Running', 'WaitingApproval', 'WaitingQuota')
            AND (?2 = 0 OR concurrency_key IS ?3)
            AND id IS NOT ?4
            AND (?5 = 0 OR project_id IS ?6)
            AND COALESCE(CASE WHEN json_valid(trigger_context)
                THEN json_extract(trigger_context, '$.__variant__') END, 'normal') = 'normal'";

/// Every run that is not finished (KT-1657), oldest first, a run parked on a
/// provider quota included with the wake time of its wait. Shadow variants
/// hold no slot and are left to their own card.
pub fn list_active_runs(
    conn: &Connection,
    visibility: Option<&RunVisibility>,
) -> Result<Vec<crate::models::ActiveRunSummary>> {
    let sql = format!(
        "SELECT {WORKFLOW_RUN_COLS} FROM workflow_runs
          WHERE status IN ('Pending', 'Running', 'WaitingApproval', 'WaitingQuota')
            AND COALESCE(CASE WHEN json_valid(trigger_context)
                THEN json_extract(trigger_context, '$.__variant__') END, 'normal') = 'normal'{}
          ORDER BY started_at ASC",
        visible_clause(visibility, 1)
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = match visibility {
        Some(v) => stmt
            .query_map(params![v.project, v.own_run], |row| Ok(row_to_run(row)))?
            .collect::<std::result::Result<Vec<_>, _>>()?,
        None => stmt
            .query_map([], |row| Ok(row_to_run(row)))?
            .collect::<std::result::Result<Vec<_>, _>>()?,
    };
    let mut names = std::collections::HashMap::new();
    let mut stmt = conn.prepare("SELECT id, name FROM workflows")?;
    for row in stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })? {
        let (id, name) = row?;
        names.insert(id, name);
    }
    Ok(rows
        .into_iter()
        .map(|run| active_run_summary(&run, names.get(&run.workflow_id).cloned()))
        .collect())
}

/// The quota wait a `WaitingQuota` run is parked on: its trailing step.
pub fn pending_wait(run: &WorkflowRun) -> Option<&QuotaWait> {
    (run.status == RunStatus::WaitingQuota)
        .then(|| run.step_results.last())
        .flatten()
        .filter(|step| step.status == RunStatus::WaitingQuota)
        .and_then(|step| step.quota_wait.as_ref())
}

/// The Gate a `WaitingApproval` run waits on: its latest waiting step's name,
/// the one a decision pinned with `gate_step` must name.
pub fn waiting_gate_step(run: &WorkflowRun) -> Option<&str> {
    (run.status == RunStatus::WaitingApproval)
        .then(|| {
            run.step_results
                .iter()
                .rev()
                .find(|step| step.status == RunStatus::WaitingApproval)
        })
        .flatten()
        .map(|step| step.step_name.as_str())
}

/// A run's row on the active board; `workflow_name` falls back to the id.
pub fn active_run_summary(
    run: &WorkflowRun,
    workflow_name: Option<String>,
) -> crate::models::ActiveRunSummary {
    let quota = pending_wait(run).map(|wait| {
        let step = run.step_results.last();
        crate::models::ActiveRunQuota {
            step_name: step.map(|s| s.step_name.clone()).unwrap_or_default(),
            agent: step.and_then(|s| s.step_agent.clone()),
            wake_at: wait.wake_at,
            reset_at: wait.reset_at,
            parked: wait.parked,
        }
    });
    crate::models::ActiveRunSummary {
        run_id: run.id.clone(),
        workflow_name: workflow_name.unwrap_or_else(|| run.workflow_id.clone()),
        workflow_id: run.workflow_id.clone(),
        project_id: run.project_id.clone(),
        status: run.status.clone(),
        started_at: run.started_at,
        parent_run_id: run.parent_run_id.clone(),
        quota,
        last_activity_at: Some(last_run_activity(run)),
        waiting_step: waiting_gate_step(run).map(str::to_owned),
    }
}

/// When the run last showed life: the end of its latest finished step (a step
/// without a recorded start does not date anything), else the run's start.
fn last_run_activity(run: &WorkflowRun) -> chrono::DateTime<Utc> {
    run.step_results
        .iter()
        .filter_map(|step| {
            let started = step.started_at?;
            let ended = started
                + chrono::Duration::milliseconds(step.duration_ms.min(i64::MAX as u64) as i64);
            Some(ended)
        })
        .max()
        .map_or(run.started_at, |ended| ended.max(run.started_at))
}

// ─── Tracker reconciliation ─────────────────────────────────────────────────

pub fn is_issue_processed(conn: &Connection, workflow_id: &str, issue_id: &str) -> Result<bool> {
    let count: u32 = conn.query_row(
        "SELECT COUNT(*) FROM workflow_tracker_processed WHERE workflow_id = ?1 AND issue_id = ?2",
        params![workflow_id, issue_id],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

pub fn mark_issue_processed(conn: &Connection, workflow_id: &str, issue_id: &str) -> Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO workflow_tracker_processed (workflow_id, issue_id, processed_at)
         VALUES (?1, ?2, ?3)",
        params![workflow_id, issue_id, Utc::now().to_rfc3339()],
    )?;
    Ok(())
}

// ─── Row mappers ────────────────────────────────────────────────────────────

/// NULL for no refs, like the other empty collections.
fn refs_column(refs: &crate::models::WorkflowRefs) -> Result<Option<String>> {
    Ok(if refs.is_empty() {
        None
    } else {
        Some(serde_json::to_string(refs)?)
    })
}

/// The shadows of every step as stored in `shadow_json`: a map from step id to
/// the step's shadows (KT-1459), with the step's merge when it has one
/// (KT-1544). They live outside `steps_json`, which the trust checks compare,
/// because a shadow never changes what the main run does.
type StepShadowMap = std::collections::BTreeMap<String, StoredStepShadows>;

/// What `shadow_json` keeps for one step: a bare list of shadows (what KT-1459
/// wrote, still read), or the list with the step's merge.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum StoredStepShadows {
    Shadows(Vec<StepShadow>),
    WithMerge {
        shadows: Vec<StepShadow>,
        merge: crate::models::ShadowMerge,
    },
}

/// Takes the shadows out of steps carrying a durable id; what the steps column
/// stores holds none, and the shadow column holds them by step id. NULL for no
/// shadow at all, like the other empty collections.
fn split_shadows(
    mut steps: Vec<WorkflowStep>,
    mut on_failure: Vec<WorkflowStep>,
) -> Result<(Vec<WorkflowStep>, Vec<WorkflowStep>, Option<String>)> {
    let mut map = StepShadowMap::new();
    for step in steps.iter_mut().chain(on_failure.iter_mut()) {
        let shadows = std::mem::take(&mut step.shadows);
        let merge = step.shadow_merge.take();
        if let (Some(id), false) = (&step.id, shadows.is_empty()) {
            map.insert(
                id.clone(),
                match merge {
                    Some(merge) => StoredStepShadows::WithMerge { shadows, merge },
                    None => StoredStepShadows::Shadows(shadows),
                },
            );
        }
    }
    let column = if map.is_empty() {
        None
    } else {
        Some(serde_json::to_string(&map)?)
    };
    Ok((steps, on_failure, column))
}

/// Gives each step the shadows the column holds for its id. An unreadable
/// column is no shadow: it never starts an extra execution.
fn attach_shadows(id: &str, raw: Option<String>, steps: &mut [WorkflowStep]) {
    let Some(raw) = raw else {
        return;
    };
    let map: StepShadowMap = match serde_json::from_str(&raw) {
        Ok(map) => map,
        Err(error) => {
            tracing::error!(workflow_id = %id, %error, "corrupt shadow_json — no shadows");
            return;
        }
    };
    for step in steps {
        match step.id.as_ref().and_then(|id| map.get(id)) {
            Some(StoredStepShadows::Shadows(shadows)) => step.shadows = shadows.clone(),
            Some(StoredStepShadows::WithMerge { shadows, merge }) => {
                step.shadows = shadows.clone();
                step.shadow_merge = Some(merge.clone());
            }
            None => {}
        }
    }
}

/// A ref map that does not parse is dropped, loudly: steps rendering one of
/// its names then fail instead of running against a guessed object.
fn refs_from_column(id: &str, raw: Option<String>) -> crate::models::WorkflowRefs {
    let Some(raw) = raw else {
        return Default::default();
    };
    serde_json::from_str(&raw).unwrap_or_else(|error| {
        tracing::error!(workflow_id = %id, %error, "corrupt refs_json — no refs");
        Default::default()
    })
}

/// A retention that does not parse keeps every run: an unreadable setting must
/// never widen what the purge deletes.
pub fn retention_from_column(id: &str, raw: Option<String>) -> Option<WorkflowRetention> {
    let raw = raw?;
    match serde_json::from_str(&raw) {
        Ok(retention) => Some(retention),
        Err(error) => {
            tracing::error!(workflow_id = %id, %error, "corrupt retention_json — keeping every run");
            Some(WorkflowRetention::KEEP_ALL)
        }
    }
}

fn row_to_workflow(row: &rusqlite::Row) -> Workflow {
    let id: String = row.get(0).unwrap_or_default();
    let trigger_str: String = row.get(3).unwrap_or_default();
    let steps_str: String = row.get(4).unwrap_or_default();
    let actions_str: String = row.get(5).unwrap_or_default();
    let safety_str: String = row.get(6).unwrap_or_default();
    let ws_config_str: Option<String> = row.get(7).unwrap_or(None);
    let concurrency: Option<u32> = row.get(8).unwrap_or(None);
    let guards_str: Option<String> = row.get(12).unwrap_or(None);
    let artifacts_str: Option<String> = row.get(13).unwrap_or(None);
    let on_failure_str: Option<String> = row.get(14).unwrap_or(None);
    let exec_allowlist_str: Option<String> = row.get(15).unwrap_or(None);
    let variables_str: Option<String> = row.get(16).unwrap_or(None);
    let retention = retention_from_column(&id, row.get(20).unwrap_or(None));
    let refs = refs_from_column(&id, row.get(21).unwrap_or(None));
    let shadows_column: Option<String> = row.get(22).unwrap_or(None);

    // These two fallbacks keep a workflow with corrupt JSON loadable (booting
    // matters), but they MUST be loud: a silently-Manual trigger kills a cron
    // workflow, and silently-empty steps make a corrupt workflow run green as
    // a no-op.
    let trigger = serde_json::from_str(&trigger_str).unwrap_or_else(|e| {
        tracing::error!(
            workflow_id = %id,
            error = %e,
            "corrupt trigger_json — falling back to Manual (scheduled/tracker triggers DISABLED for this workflow)"
        );
        WorkflowTrigger::Manual
    });
    let mut steps: Vec<WorkflowStep> = serde_json::from_str(&steps_str).unwrap_or_else(|e| {
        tracing::error!(
            workflow_id = %id,
            error = %e,
            "corrupt steps_json — falling back to ZERO steps (this workflow would run as a no-op)"
        );
        Vec::new()
    });
    let mut on_failure: Vec<WorkflowStep> = on_failure_str
        .as_deref()
        .and_then(|s| serde_json::from_str::<Vec<WorkflowStep>>(s).ok())
        .unwrap_or_default();
    attach_shadows(&id, shadows_column.clone(), &mut steps);
    attach_shadows(&id, shadows_column, &mut on_failure);

    Workflow {
        id,
        name: row.get(1).unwrap_or_default(),
        project_id: row.get(2).unwrap_or(None),
        trigger,
        steps,
        actions: serde_json::from_str(&actions_str).unwrap_or_default(),
        safety: serde_json::from_str(&safety_str).unwrap_or(WorkflowSafety {
            sandbox: false,
            max_files: None,
            max_lines: None,
            require_approval: false,
        }),
        workspace_config: ws_config_str.and_then(|s| serde_json::from_str(&s).ok()),
        concurrency_limit: concurrency,
        concurrency_key: row.get(18).unwrap_or(None),
        // A corrupt scope narrows to the single-project behaviour.
        project_scope: row
            .get::<_, Option<String>>(19)
            .unwrap_or(None)
            .and_then(|s| serde_json::from_str(&s).ok()),
        retention,
        refs,
        // Defensive: a corrupt JSON blob in `guards` should NOT silently
        // disable the safety net — fall back to the column being absent
        // (= backend defaults applied) so the runner still kills runaway
        // runs. Logging would be nice to add when we wire structured
        // tracing for the workflow engine.
        guards: guards_str
            .as_deref()
            .and_then(|s| serde_json::from_str::<WorkflowGuards>(s).ok()),
        // Same defensive pattern: corrupt artifacts JSON falls back to
        // empty (workflow runs without artifact persistence) instead of
        // failing the whole load. The user sees missing artifacts in
        // the UI rather than a workflow that won't list at all.
        artifacts: artifacts_str
            .as_deref()
            .and_then(|s| {
                serde_json::from_str::<::std::collections::HashMap<String, ArtifactSpec>>(s).ok()
            })
            .unwrap_or_default(),
        // Same defensive pattern as artifacts: corrupt JSON or missing
        // column → empty rollback chain. The main pipeline still runs;
        // only the safety net is silently skipped.
        on_failure,
        // 0.7.0 Phase 5 — defensive parse; corrupt allowlist JSON →
        // empty (Exec disabled). Failing closed is the right default
        // for a security-sensitive feature.
        exec_allowlist: exec_allowlist_str
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<String>>(s).ok())
            .unwrap_or_default(),
        // 0.6.0 UX pass — defensive parse; corrupt JSON / missing
        // column → empty (legacy workflows without manual variables).
        variables: variables_str
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<PromptVariable>>(s).ok())
            .unwrap_or_default(),
        enabled: row.get::<_, i32>(9).unwrap_or(1) != 0,
        pinned: row.get::<_, i32>(17).unwrap_or(0) != 0,
        created_at: parse_dt(row.get::<_, String>(10).unwrap_or_default()),
        updated_at: parse_dt(row.get::<_, String>(11).unwrap_or_default()),
    }
}

fn row_to_run(row: &rusqlite::Row) -> WorkflowRun {
    let status_str: String = row.get(2).unwrap_or_default();
    let ctx_str: Option<String> = row.get(3).unwrap_or(None);
    let results_str: String = row.get(4).unwrap_or_default();
    // Batch columns 9..13 were added in migration 029, parent_run_id in 030.
    // If the query only selected the legacy columns we fall back to sane
    // defaults via unwrap_or (row.get returns Err on missing index).
    let run_type: String = row.get(9).unwrap_or_else(|_| "linear".to_string());
    let batch_total: i64 = row.get(10).unwrap_or(0);
    let batch_completed: i64 = row.get(11).unwrap_or(0);
    let batch_failed: i64 = row.get(12).unwrap_or(0);
    let batch_name: Option<String> = row.get(13).unwrap_or(None);
    let parent_run_id: Option<String> = row.get(14).unwrap_or(None);
    // 0.7.0 Phase 6 — state map. Tolerant: missing column on legacy
    // rows or corrupt JSON falls back to empty (the run still loads,
    // just without prior state — fresh runs aren't affected).
    let state_str: Option<String> = row.get(15).unwrap_or(None);
    // 0.7.0 — branches preserved by the runner during worktree cleanup.
    // Same tolerance as `state` for legacy / corrupt rows.
    let produced_branches_str: Option<String> = row.get(16).unwrap_or(None);
    let batch_no_response: i64 = row.get(17).unwrap_or(0);
    let concurrency_key: Option<String> = row.get(18).unwrap_or(None);
    let triggered_by_run_id: Option<String> = row.get(19).unwrap_or(None);
    let project_id: Option<String> = row.get(20).unwrap_or(None);
    let outcome: Option<String> = row.get(21).unwrap_or(None);

    WorkflowRun {
        id: row.get(0).unwrap_or_default(),
        workflow_id: row.get(1).unwrap_or_default(),
        status: parse_run_status(&status_str),
        trigger_context: ctx_str.and_then(|s| serde_json::from_str(&s).ok()),
        step_results: serde_json::from_str(&results_str).unwrap_or_default(),
        tokens_used: row.get::<_, i64>(5).unwrap_or(0) as u64,
        shadow_tokens_used: row.get::<_, i64>(22).unwrap_or(0) as u64,
        workspace_path: row.get(6).unwrap_or(None),
        started_at: parse_dt(row.get::<_, String>(7).unwrap_or_default()),
        finished_at: row
            .get::<_, Option<String>>(8)
            .unwrap_or(None)
            .map(parse_dt),
        run_type,
        batch_total: batch_total as u32,
        batch_completed: batch_completed as u32,
        batch_failed: batch_failed as u32,
        batch_no_response: batch_no_response as u32,
        batch_name,
        parent_run_id,
        state: state_str
            .as_deref()
            .and_then(|s| {
                serde_json::from_str::<::std::collections::HashMap<String, String>>(s).ok()
            })
            .unwrap_or_default(),
        produced_branches: produced_branches_str
            .as_deref()
            .and_then(|s| serde_json::from_str::<Vec<crate::models::ProducedBranch>>(s).ok())
            .unwrap_or_default(),
        concurrency_key,
        triggered_by_run_id,
        project_id,
        outcome: outcome.as_deref().and_then(WorkflowRunOutcome::from_db_str),
        // Derived, filled by enrich_parent_provenance (never from a column).
        parent_workflow_id: None,
        parent_workflow_name: None,
        parent_run_started_at: None,
    }
}

/// The column list used in every SELECT that wants the full WorkflowRun.
/// Centralized so adding/removing columns doesn't drift between queries.
const WORKFLOW_RUN_COLS: &str = "id, workflow_id, status, trigger_context, step_results_json, \
    tokens_used, workspace_path, started_at, finished_at, \
    run_type, batch_total, batch_completed, batch_failed, batch_name, parent_run_id, state, \
    produced_branches, batch_no_response, concurrency_key, triggered_by_run_id, project_id, outcome, \
    shadow_tokens_used";

/// Blanks every step's `output` inside SQLite, leaving names, statuses and
/// timings intact. `output` is the entire weight of the column — measured at
/// 100% of a 3.9 MB row, all other fields together under 700 bytes — and it is
/// only ever rendered on an opened run, never in a list.
///
/// Emptied rather than removed: `StepResult::output` has no serde default, so a
/// missing key fails the whole `Vec<StepResult>` decode and `row_to_run` would
/// silently hand back zero steps — breaking the step counters that listings
/// actually need. Invalid JSON yields `[]`, matching row_to_run's own fallback.
const STEP_RESULTS_WITHOUT_OUTPUTS: &str = "CASE WHEN json_valid(step_results_json) \
    THEN (SELECT json_group_array(json_set(value, '$.output', '')) \
          FROM json_each(step_results_json)) \
    ELSE '[]' END";

/// [`WORKFLOW_RUN_COLS`] for the listing paths: same shape and column order, so
/// `row_to_run` reads it unchanged, minus the step outputs.
fn workflow_run_cols_without_outputs() -> String {
    WORKFLOW_RUN_COLS.replacen("step_results_json", STEP_RESULTS_WITHOUT_OUTPUTS, 1)
}

// At boot every `Running`/`Pending` run is a zombie: no grace window (cutoff 0).
fn boot_reconcile(conn: &Connection, boot: &mut super::BootReport) -> Result<()> {
    match reconcile_stale_runs(conn, 0) {
        Ok(runs) => {
            if !runs.is_empty() {
                tracing::info!("Reconciled {} zombie workflow_runs left 'Running'/'Pending' by a previous process → Interrupted", runs.len());
            }
            boot.interrupted = runs;
        }
        Err(e) => tracing::warn!("Failed to reconcile stale workflow_runs: {}", e),
    }
    Ok(())
}
inventory::submit! { super::BootStep { order: 50, run: boot_reconcile } }
