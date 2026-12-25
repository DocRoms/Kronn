//! Run retention (KT-984): what may be trimmed from old workflow runs, and how.
//!
//! The default action blanks the step outputs of old runs in place: the row,
//! its status, timings, counters and every link to it stay, so no foreign key
//! cascade fires. Deleting whole rows goes through the same eligibility rules,
//! per class of run (KT-1100): no-op runs after a short default window, the
//! others only when opted in (`run_retention_days`), each overridable by a
//! workflow's own retention.
use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::WorkflowRetention;

/// Statuses a run never leaves. `Interrupted`, `WaitingApproval` and
/// `WaitingQuota` are absent on purpose: they resume from their step results.
const TERMINAL_STATUSES: &str = "'Success','Partial','Failed','Cancelled','StoppedByGuard'";

/// Plain workflow runs. Batch and compare rows carry human and AI ratings and
/// the provenance of their child discussions.
const PLAIN_RUN_TYPES: &str = "'linear','subworkflow'";

/// Every column that points at a workflow run and makes it "referenced": a run
/// named here is never deleted, and never trimmed unless the column is one of
/// [`LINK_ONLY_COLUMNS`].
///
/// Columns that point at a run but are not listed here are logs with their own
/// lifetime and read no step output: `agent_decisions.run_id`,
/// `api_call_logs.run_id`, `execution_variable_snapshots.run_id`,
/// `workflow_step_room_sessions.run_id`. Nor are the rows a run owns outright,
/// [`OWNED_COLUMNS`]. `shared_runs.id` is not listed either:
/// every workflow run has that card, which renders step names and links to the
/// run rather than reading its outputs; listing it would protect every run.
pub const REFERENCING_COLUMNS: &[(&str, &str)] = &[
    // A run another run was launched from (sub-workflow, batch, retry).
    ("workflow_runs", "parent_run_id"),
    // The run whose TriggerWorkflow step started this one.
    ("workflow_runs", "triggered_by_run_id"),
    // The finished run this one relaunched (KT-2088).
    ("workflow_runs", "relaunched_from_run_id"),
    // The run a batch child discussion belongs to.
    ("discussions", "workflow_run_id"),
    // An ad-hoc comparison and its ordered scope.
    ("compare_run_scopes", "run_id"),
    // AI judge passes over a comparison.
    ("batch_compare_judge_runs", "run_id"),
    // Human (`manual_score`) and AI ratings.
    ("batch_compare_evaluations", "run_id"),
    // Live page data points and publications produced by the run.
    ("live_page_dataset_points", "workflow_run_id"),
    ("live_page_publications", "workflow_run_id"),
    // A question whose answer resumes the run.
    ("discussion_questions", "resume_run_id"),
    // Room messages attributed to one of the run's steps.
    ("workflow_step_room_activities", "run_id"),
    // An Artifact a person made from one of its step executions (KT-1990):
    // the library folder names the run, and deleting the run deletes it.
    ("step_execution_artifacts", "run_id"),
];

/// KT-2142 — columns whose rows keep what they show and only link to the run:
/// a child run its own steps, a Live Page point its payload, a publication its
/// dataset names and counts. They hold the run's row against deletion, never
/// its step outputs.
pub const LINK_ONLY_COLUMNS: &[(&str, &str)] = &[
    ("workflow_runs", "parent_run_id"),
    ("workflow_runs", "triggered_by_run_id"),
    ("workflow_runs", "relaunched_from_run_id"),
    ("live_page_dataset_points", "workflow_run_id"),
    ("live_page_publications", "workflow_run_id"),
];

/// Columns whose rows belong to the run itself and go with it (ON DELETE
/// CASCADE). Every run has some, so listing them as references would protect
/// every run.
pub const OWNED_COLUMNS: &[(&str, &str)] = &[
    // The definitions the run froze when it started.
    ("workflow_run_pins", "run_id"),
    // What the shadows of its steps answered (KT-1459).
    ("step_shadow_runs", "run_id"),
    // The merged result and the provenance of a merged step (KT-1544).
    ("step_shadow_merges", "run_id"),
];

/// What a blanked step output reads afterwards.
pub const REMOVED_OUTPUT: &str = "[Output removed by run retention]";

/// Rows rewritten per transaction: a step payload can weigh megabytes, and the
/// write connection is shared with every request.
pub const CHUNK_ROWS: usize = 25;

/// The referencing columns that keep a run's step outputs: every one for a
/// deletion (`Some(class)`), all but [`LINK_ONLY_COLUMNS`] for a compaction.
fn holding_columns(
    class: Option<RunClass>,
) -> impl Iterator<Item = &'static (&'static str, &'static str)> {
    REFERENCING_COLUMNS
        .iter()
        .filter(move |column| class.is_some() || !LINK_ONLY_COLUMNS.contains(column))
}

fn not_referenced(alias: &str, class: Option<RunClass>) -> String {
    holding_columns(class)
        .map(|(table, column)| {
            // A no-op run's own publication changed nothing: it does not hold it.
            let unchanged = if class == Some(RunClass::NoOp) && *table == "live_page_publications" {
                " AND (points_added > 0 OR points_removed > 0
                       OR COALESCE(changed_datasets_json, '[]') <> '[]')"
            } else {
                ""
            };
            format!(
                " AND {alias}.id NOT IN (SELECT {column} FROM {table} WHERE {column} IS NOT NULL{unchanged})"
            )
        })
        .collect()
}

/// The runs retention may touch, as a WHERE clause on `alias`. `?1` is the
/// cutoff: an RFC 3339 instant, compared as text like every stored timestamp.
/// A run that still owns a worktree (`workspace_path`) is left alone, and so
/// is a child whose parent can still resume and read it, and a Failed run
/// resumable from its failed step with its children (KT-2088: its dedicated
/// pin, never any pin it kept). Not its grandchildren: a grandchild's result
/// was brought back into its parent's saved result, which is what a resume
/// replays (see `a_resumable_failure_protects_its_children_not_grandchildren`).
pub(crate) fn eligible_runs(alias: &str) -> String {
    eligible_runs_of(alias, None)
}

fn eligible_runs_of(alias: &str, class: Option<RunClass>) -> String {
    format!(
        "{alias}.status IN ({TERMINAL_STATUSES})
         AND {alias}.finished_at IS NOT NULL
         AND {alias}.finished_at < ?1
         AND {alias}.run_type IN ({PLAIN_RUN_TYPES})
         AND {alias}.workspace_path IS NULL
         AND NOT EXISTS (
             SELECT 1 FROM workflow_runs parent
              WHERE parent.id = {alias}.parent_run_id
                AND parent.status NOT IN ({TERMINAL_STATUSES})
         )
         AND NOT EXISTS (
             SELECT 1 FROM workflow_run_pins resumable
              WHERE resumable.run_id IN ({alias}.id, {alias}.parent_run_id)
                AND resumable.kind = '{RESUMABLE}'
         ){}",
        not_referenced(alias, class),
        RESUMABLE = crate::db::workflow_run_pins::RESUMABLE_FAILURE,
    )
}

/// The candidates of one compaction chunk, oldest first. Kept separate so the
/// query-plan test checks the exact statement the purge runs. The index is
/// named: on a table without statistics the planner may pick another one and
/// read every candidate's row, payload included.
pub(crate) fn payload_candidates_sql() -> String {
    format!(
        "SELECT run.id FROM workflow_runs run INDEXED BY idx_workflow_runs_payload_retention
          WHERE run.payload_compacted_at IS NULL AND {}
          ORDER BY run.finished_at
          LIMIT ?2",
        eligible_runs("run")
    )
}

/// KT-2142 — the same candidates restricted to the runs of workflow `?3`
/// started before `?4`; the workflow's runs come from the summary index, so
/// no payload is read either.
pub(crate) fn workflow_payload_candidates_sql() -> String {
    format!(
        "SELECT run.id FROM workflow_runs run INDEXED BY idx_workflow_runs_payload_retention
          WHERE run.payload_compacted_at IS NULL AND {}
            AND run.id IN (SELECT mine.id FROM workflow_runs mine
                             INDEXED BY idx_workflow_runs_summary
                            WHERE mine.workflow_id = ?3 AND mine.started_at < ?4)
          ORDER BY run.finished_at
          LIMIT ?2",
        eligible_runs("run")
    )
}

/// The cutoff for a retention of `days`.
pub fn cutoff(now: DateTime<Utc>, days: u32) -> String {
    cutoff_hours(now, days.saturating_mul(24))
}

/// The cutoff for a retention of `hours`.
pub(crate) fn cutoff_hours(now: DateTime<Utc>, hours: u32) -> String {
    (now - chrono::Duration::hours(i64::from(hours))).to_rfc3339()
}

/// Blank the step outputs of at most `limit` eligible runs finished before
/// `cutoff`, keeping every other field of each step. Returns the rows changed;
/// fewer than `limit` means nothing is left to do.
pub fn compact_run_payloads_chunk(conn: &Connection, cutoff: &str, limit: usize) -> Result<usize> {
    let ids = select_ids(
        conn,
        &payload_candidates_sql(),
        params![cutoff, limit as i64],
    )?;
    compact_runs(conn, &ids)
}

/// [`compact_run_payloads_chunk`] over the runs of `workflow_id` started
/// before `started_before` (the count rule passes the K-th newest start).
pub(crate) fn compact_workflow_payloads_chunk(
    conn: &Connection,
    workflow_id: &str,
    cutoff: &str,
    started_before: &str,
    limit: usize,
) -> Result<usize> {
    let ids = select_ids(
        conn,
        &workflow_payload_candidates_sql(),
        params![cutoff, limit as i64, workflow_id, started_before],
    )?;
    compact_runs(conn, &ids)
}

fn select_ids(conn: &Connection, sql: &str, args: impl rusqlite::Params) -> Result<Vec<String>> {
    Ok(conn
        .prepare(sql)?
        .query_map(args, |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Blank the outputs of `ids` in one transaction. A step keeps its size in
/// `output_bytes`, so the run view still grades what it weighed.
fn compact_runs(conn: &Connection, ids: &[String]) -> Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let ids = serde_json::to_string(ids)?;
    let tx = conn.unchecked_transaction()?;
    // What the shadows of those runs' steps answered goes with the outputs it
    // was compared to (KT-1459).
    tx.execute(
        "UPDATE step_shadow_runs SET output = ?2
          WHERE output <> '' AND output <> ?2 AND run_id IN (SELECT value FROM json_each(?1))",
        params![ids, REMOVED_OUTPUT],
    )?;
    tx.execute(
        "UPDATE step_shadow_merges SET merged_output = ?2
          WHERE merged_output <> '' AND merged_output <> ?2
            AND run_id IN (SELECT value FROM json_each(?1))",
        params![ids, REMOVED_OUTPUT],
    )?;
    let changed = tx.execute(
        "UPDATE workflow_runs
            SET step_results_json = CASE WHEN json_valid(step_results_json)
                    THEN (SELECT json_group_array(
                              CASE WHEN COALESCE(json_extract(value, '$.output'), '') = ''
                                   THEN json(value)
                                   ELSE json_set(value, '$.output', ?2, '$.output_bytes',
                                        COALESCE(json_extract(value, '$.output_bytes'),
                                                 octet_length(json_extract(value, '$.output'))))
                              END)
                            FROM json_each(step_results_json))
                    ELSE '[]' END,
                payload_compacted_at = ?3
          WHERE payload_compacted_at IS NULL AND id IN (SELECT value FROM json_each(?1))",
        params![ids, REMOVED_OUTPUT, Utc::now().to_rfc3339()],
    )?;
    tx.commit()?;
    Ok(changed)
}

/// KT-2142 — the start of the `keep`-th newest run of `workflow_id`: the
/// runs started before it are past the count rule. `None` under `keep` runs.
pub(crate) fn keep_last_boundary(
    conn: &Connection,
    workflow_id: &str,
    keep: u32,
) -> Result<Option<String>> {
    if keep == 0 {
        return Ok(None);
    }
    Ok(conn
        .query_row(
            "SELECT started_at FROM workflow_runs INDEXED BY idx_workflow_runs_summary
              WHERE workflow_id = ?1 ORDER BY started_at DESC LIMIT 1 OFFSET ?2",
            params![workflow_id, i64::from(keep) - 1],
            |row| row.get(0),
        )
        .optional()?)
}

/// KT-2142 — workflows that start on their own (cron, tracker, watch): their
/// runs repeat, so their payloads are bounded without anyone choosing it.
pub(crate) fn scheduled_workflow_ids(conn: &Connection) -> Result<Vec<String>> {
    select_ids(
        conn,
        "SELECT id FROM workflows
          WHERE json_valid(trigger_json)
            AND json_extract(trigger_json, '$.type') IN ('Cron', 'Tracker', 'Watch')
          ORDER BY id",
        [],
    )
}

/// An `Interrupted` run that nothing can resume any more, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AbandonedRun {
    pub id: String,
    pub reason: String,
    pub workspace_path: Option<String>,
}

/// KT-2142 — `Interrupted` runs that stopped before `cutoff` and can no longer
/// resume: a batch, a child whose parent ended, a run whose worktree is gone.
/// One without a worktree resumes in place, so it counts only once it stopped
/// before `resumable_cutoff` (the worktree reclaim's lifetime; `None` = never).
/// A run whose worktree is still on disk is left to the worktree reclaim.
pub(crate) fn abandoned_interrupted_runs(
    conn: &Connection,
    cutoff: &str,
    resumable_cutoff: Option<&str>,
) -> Result<Vec<AbandonedRun>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT run.id, run.run_type, run.workspace_path, run.parent_run_id,
                parent.id IS NOT NULL, COALESCE(parent.status IN ({TERMINAL_STATUSES}), 0),
                COALESCE(run.finished_at, run.started_at)
           FROM workflow_runs run INDEXED BY idx_workflow_runs_status
           LEFT JOIN workflow_runs parent ON parent.id = run.parent_run_id
          WHERE run.status = 'Interrupted' AND COALESCE(run.finished_at, run.started_at) < ?1
          ORDER BY run.started_at"
    ))?;
    let rows = stmt
        .query_map(params![cutoff], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, bool>(4)?,
                row.get::<_, bool>(5)?,
                row.get::<_, String>(6)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut abandoned = Vec::new();
    for (id, run_type, workspace, parent, parent_exists, parent_ended, stopped) in rows {
        let workspace_path = workspace.clone();
        let reason = if run_type == "batch" {
            "a batch run cannot be resumed".to_string()
        } else if parent.is_some() {
            if parent_exists && !parent_ended {
                continue;
            }
            "its parent run ended, and only the parent resumes a child".to_string()
        } else if let Some(path) = workspace {
            if std::path::Path::new(&path).exists() {
                continue;
            }
            format!("its worktree {path} is gone")
        } else {
            match resumable_cutoff {
                Some(bound) if stopped.as_str() < bound => {
                    "nobody resumed it within the interrupted-run lifetime \
                     (server.interrupted_worktree_ttl_days)"
                        .to_string()
                }
                _ => continue,
            }
        };
        abandoned.push(AbandonedRun {
            id,
            reason,
            workspace_path,
        });
    }
    Ok(abandoned)
}

/// Settle an abandoned run as the code settles an orphaned wait: `Failed`, the
/// reason on its last step, its shared card in step. `false` when it resumed.
pub(crate) fn settle_abandoned_run(conn: &Connection, run: &AbandonedRun) -> Result<bool> {
    let stop = format!(
        "Settled by run retention: interrupted and never resumed; {}.",
        run.reason
    );
    let changed = conn.execute(
        "UPDATE workflow_runs
            SET status = 'Failed', finished_at = COALESCE(finished_at, ?3),
                step_results_json = CASE
                    WHEN json_valid(step_results_json) AND json_array_length(step_results_json) > 0
                    THEN json_set(step_results_json, '$[#-1].terminal_stop', ?2,
                            '$[#-1].status', CASE
                                WHEN json_extract(step_results_json, '$[#-1].status') IN ('Running','Pending','WaitingApproval','WaitingQuota')
                                THEN 'Interrupted' ELSE json_extract(step_results_json, '$[#-1].status') END)
                    ELSE step_results_json END
          WHERE id = ?1 AND status = 'Interrupted'",
        params![run.id, stop, Utc::now().to_rfc3339()],
    )?;
    if changed == 1 {
        // A checkout gone from disk is forgotten as the worktree reclaim does.
        if let Some(path) = run.workspace_path.as_deref() {
            if !std::path::Path::new(path).exists() {
                crate::db::workflows::forget_removed_workspace(conn, path)?;
            }
        }
        if let Some(stored) = crate::db::workflows::get_run(conn, &run.id)? {
            crate::db::shared_runs::sync_workflow(conn, &stored)?;
        }
    }
    Ok(changed == 1)
}

/// KT-2142 — stored bytes of one workflow's runs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct WorkflowStorage {
    pub workflow_id: String,
    pub workflow_name: Option<String>,
    pub scheduled: bool,
    pub runs: u64,
    pub compacted_runs: u64,
    /// Bytes of the step results the runs store.
    pub bytes: u64,
    pub largest_run_bytes: u64,
}

/// The `limit` workflows storing the most. `octet_length` reads the record
/// header only, so the scan skips every payload.
pub(crate) fn largest_workflows(conn: &Connection, limit: usize) -> Result<Vec<WorkflowStorage>> {
    let mut stmt = conn.prepare(
        "SELECT run.workflow_id, workflow.name,
                COALESCE(json_valid(workflow.trigger_json)
                         AND json_extract(workflow.trigger_json, '$.type')
                             IN ('Cron', 'Tracker', 'Watch'), 0),
                COUNT(*), SUM(run.payload_compacted_at IS NOT NULL),
                SUM(octet_length(run.step_results_json)),
                MAX(octet_length(run.step_results_json))
           FROM workflow_runs run NOT INDEXED
           LEFT JOIN workflows workflow ON workflow.id = run.workflow_id
          GROUP BY run.workflow_id
          ORDER BY 6 DESC
          LIMIT ?1",
    )?;
    let rows = stmt
        .query_map(params![limit as i64], |row| {
            Ok(WorkflowStorage {
                workflow_id: row.get(0)?,
                workflow_name: row.get(1)?,
                scheduled: row.get(2)?,
                runs: row.get::<_, i64>(3)?.max(0) as u64,
                compacted_runs: row.get::<_, i64>(4)?.max(0) as u64,
                bytes: row.get::<_, Option<i64>>(5)?.unwrap_or(0).max(0) as u64,
                largest_run_bytes: row.get::<_, Option<i64>>(6)?.unwrap_or(0).max(0) as u64,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// KT-2142 — uncompacted runs grouped by what keeps their outputs.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RetentionHold {
    /// `not_finished`, `rated`, `worktree`, `parent_resumable`,
    /// `referenced:<table>.<column>`, `scheduled_window` or `manual_window`.
    pub reason: String,
    pub runs: u64,
    pub bytes: u64,
}

/// What retention cannot reach yet, and why. The reasons come from the index
/// (no payload read), the sizes from the record headers; both are joined here.
pub(crate) fn retention_holds(conn: &Connection) -> Result<Vec<RetentionHold>> {
    let referenced: String = holding_columns(None)
        .map(|(table, column)| {
            format!(
                " WHEN run.id IN (SELECT {column} FROM {table} WHERE {column} IS NOT NULL)
                  THEN 'referenced:{table}.{column}'"
            )
        })
        .collect();
    let sql = format!(
        "WITH reason AS MATERIALIZED (
             SELECT run.id, CASE
                 WHEN run.status NOT IN ({TERMINAL_STATUSES}) THEN 'not_finished'
                 WHEN run.run_type NOT IN ({PLAIN_RUN_TYPES}) THEN 'rated'
                 WHEN run.workspace_path IS NOT NULL THEN 'worktree'
                 WHEN EXISTS (SELECT 1 FROM workflow_runs parent
                               WHERE parent.id = run.parent_run_id
                                 AND parent.status NOT IN ({TERMINAL_STATUSES}))
                      THEN 'parent_resumable'{referenced}
                 ELSE 'window' END AS reason
               FROM workflow_runs run INDEXED BY idx_workflow_runs_payload_retention
              WHERE run.payload_compacted_at IS NULL),
         size AS MATERIALIZED (
             SELECT run.id, run.workflow_id, octet_length(run.step_results_json) AS bytes
               FROM workflow_runs run NOT INDEXED)
         SELECT CASE WHEN reason.reason <> 'window' THEN reason.reason
                     WHEN COALESCE(json_valid(workflow.trigger_json)
                                   AND json_extract(workflow.trigger_json, '$.type')
                                       IN ('Cron', 'Tracker', 'Watch'), 0)
                     THEN 'scheduled_window' ELSE 'manual_window' END AS why,
                COUNT(*), SUM(size.bytes)
           FROM reason JOIN size ON size.id = reason.id
           LEFT JOIN workflows workflow ON workflow.id = size.workflow_id
          GROUP BY why
          ORDER BY 3 DESC"
    );
    let rows = conn
        .prepare(&sql)?
        .query_map([], |row| {
            Ok(RetentionHold {
                reason: row.get(0)?,
                runs: row.get::<_, i64>(1)?.max(0) as u64,
                bytes: row.get::<_, Option<i64>>(2)?.unwrap_or(0).max(0) as u64,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// The classes of finished run a retention window applies to (KT-1100).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunClass {
    /// Successful runs classified as having changed nothing.
    NoOp,
    /// Every other successful run, unclassified ones included.
    Success,
    /// Partial, failed, cancelled and guard-stopped runs.
    Failure,
}

impl RunClass {
    pub const ALL: [RunClass; 3] = [RunClass::NoOp, RunClass::Success, RunClass::Failure];

    fn clause(self, alias: &str) -> String {
        match self {
            Self::NoOp => format!("{alias}.status = 'Success' AND {alias}.outcome = 'no_op'"),
            Self::Success => {
                format!("{alias}.status = 'Success' AND {alias}.outcome IS NOT 'no_op'")
            }
            Self::Failure => {
                format!("{alias}.status IN ('Partial','Failed','Cancelled','StoppedByGuard')")
            }
        }
    }
}

/// Which workflows' runs a deletion chunk reads.
#[derive(Debug, Clone)]
pub enum WorkflowScope {
    /// One workflow, under its own retention.
    Only(String),
    /// Every workflow but these, under the global retention.
    Except(Vec<String>),
}

pub(crate) fn delete_candidates_sql(class: RunClass, scope: &WorkflowScope) -> String {
    let scope = match scope {
        WorkflowScope::Only(_) => "run.workflow_id = ?3",
        WorkflowScope::Except(_) => "run.workflow_id NOT IN (SELECT value FROM json_each(?3))",
    };
    format!(
        "SELECT run.id FROM workflow_runs run
          WHERE {} AND {scope} AND {}
          ORDER BY run.finished_at
          LIMIT ?2",
        class.clause("run"),
        eligible_runs_of("run", Some(class))
    )
}

/// Delete at most `limit` eligible runs of `class` in `scope` finished before
/// `cutoff`, with the same eligibility rules as the payload trim: a run that
/// still owns a worktree or that something points at stays.
pub(crate) fn delete_runs_chunk(
    conn: &Connection,
    class: RunClass,
    scope: &WorkflowScope,
    cutoff: &str,
    limit: usize,
) -> Result<usize> {
    let sql = format!(
        "DELETE FROM workflow_runs WHERE id IN ({})",
        delete_candidates_sql(class, scope)
    );
    let scope_param = match scope {
        WorkflowScope::Only(id) => id.clone(),
        WorkflowScope::Except(ids) => serde_json::to_string(ids)?,
    };
    Ok(conn.execute(&sql, params![cutoff, limit as i64, scope_param])?)
}

/// Every workflow carrying its own retention, read before a pass.
pub(crate) fn workflow_retentions(conn: &Connection) -> Result<Vec<(String, WorkflowRetention)>> {
    let mut stmt =
        conn.prepare("SELECT id, retention_json FROM workflows WHERE retention_json IS NOT NULL")?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, raw)| {
            let retention = crate::db::workflows::retention_from_column(&id, raw)?;
            Some((id, retention))
        })
        .collect())
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    const OLD: &str = "2026-01-01T00:00:00+00:00";
    const CUTOFF: &str = "2026-06-01T00:00:00+00:00";

    fn db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        // Reference rows below point at runs only; their other parents are
        // irrelevant to what retention reads.
        conn.execute_batch("PRAGMA foreign_keys=OFF;").unwrap();
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
             VALUES ('wf', 'Revue é', '\"Manual\"', '[]', ?1, ?1)",
            [OLD],
        )
        .unwrap();
        conn
    }

    fn payload(output: &str) -> String {
        serde_json::json!([
            {"step_name": "Analyse 🚀", "status": "Success", "output": output,
             "tokens_used": 12, "duration_ms": 30},
            {"step_name": "vide", "status": "Success", "output": "",
             "tokens_used": null, "duration_ms": 1}
        ])
        .to_string()
    }

    fn run(conn: &Connection, id: &str, status: &str, run_type: &str, finished_at: Option<&str>) {
        conn.execute(
            "INSERT INTO workflow_runs
                 (id, workflow_id, status, step_results_json, tokens_used, started_at,
                  finished_at, run_type)
             VALUES (?1, 'wf', ?2, ?3, 42, ?4, ?5, ?6)",
            params![
                id,
                status,
                payload(&"x".repeat(50_000)),
                OLD,
                finished_at,
                run_type
            ],
        )
        .unwrap();
    }

    /// Insert a row in `table` whose `column` names `run_id`, filling every
    /// other required column with a placeholder.
    fn reference(conn: &Connection, table: &str, column: &str, run_id: &str) {
        let columns: Vec<(String, String, bool, bool)> = conn
            .prepare(&format!("PRAGMA table_info({table})"))
            .unwrap()
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)? != 0,
                    row.get::<_, Option<String>>(4)?.is_some(),
                ))
            })
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        let mut names = Vec::new();
        let mut values: Vec<String> = Vec::new();
        for (name, kind, not_null, has_default) in columns {
            let value = if name == column {
                run_id.to_string()
            } else if table == "shared_runs" && name == "kind" {
                "workflow".into()
            } else if table == "shared_runs" && name == "status" {
                "success".into()
            } else if not_null && !has_default {
                if kind.eq_ignore_ascii_case("INTEGER") {
                    "1".into()
                } else {
                    format!("{table}-{name}-{run_id}")
                }
            } else {
                continue;
            };
            names.push(name);
            values.push(value);
        }
        let placeholders: Vec<String> = (1..=values.len()).map(|i| format!("?{i}")).collect();
        conn.execute(
            &format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                names.join(", "),
                placeholders.join(", ")
            ),
            rusqlite::params_from_iter(values.iter()),
        )
        .unwrap_or_else(|e| panic!("seed {table}.{column}: {e}"));
    }

    fn compacted(conn: &Connection, id: &str) -> bool {
        conn.query_row(
            "SELECT payload_compacted_at IS NOT NULL FROM workflow_runs WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn compact_all(conn: &Connection) -> usize {
        let mut total = 0;
        loop {
            let n = compact_run_payloads_chunk(conn, CUTOFF, CHUNK_ROWS).unwrap();
            total += n;
            if n < CHUNK_ROWS {
                return total;
            }
        }
    }

    #[test]
    fn only_old_terminal_plain_unreferenced_runs_are_trimmed() {
        // KT-984 DAT-1 / WF-9 — the purge deleted compares, batches and runs
        // still owning a worktree, cascading into human ratings.
        let conn = db();
        run(&conn, "plain", "Success", "linear", Some(OLD));
        run(&conn, "plain-failed", "Failed", "linear", Some(OLD));
        run(&conn, "parent-done", "Success", "linear", Some(OLD));
        run(&conn, "sub-of-done", "Success", "subworkflow", Some(OLD));
        conn.execute(
            "UPDATE workflow_runs SET parent_run_id = 'parent-done' WHERE id = 'sub-of-done'",
            [],
        )
        .unwrap();

        run(
            &conn,
            "recent",
            "Success",
            "linear",
            Some("2026-09-01T00:00:00+00:00"),
        );
        run(&conn, "running", "Running", "linear", None);
        run(&conn, "interrupted", "Interrupted", "linear", Some(OLD));
        run(&conn, "waiting", "WaitingApproval", "linear", Some(OLD));
        run(&conn, "worktree", "Success", "linear", Some(OLD));
        conn.execute(
            "UPDATE workflow_runs SET workspace_path = '/repo/.kronn/worktrees/run' WHERE id = 'worktree'",
            [],
        )
        .unwrap();
        run(&conn, "batch", "Success", "batch", Some(OLD));
        run(&conn, "compare", "Success", "compare", Some(OLD));
        run(
            &conn,
            "waiting-parent",
            "WaitingApproval",
            "linear",
            Some(OLD),
        );
        run(
            &conn,
            "child-of-waiting",
            "Success",
            "subworkflow",
            Some(OLD),
        );
        conn.execute(
            "UPDATE workflow_runs SET parent_run_id = 'waiting-parent' WHERE id = 'child-of-waiting'",
            [],
        )
        .unwrap();

        let mut referenced = Vec::new();
        for (table, column) in REFERENCING_COLUMNS {
            let id = format!("ref-{table}-{column}");
            run(&conn, &id, "Success", "linear", Some(OLD));
            if *table == "workflow_runs" {
                // The referencing row is another, recent run.
                let child = format!("{id}-child");
                run(
                    &conn,
                    &child,
                    "Success",
                    "linear",
                    Some("2026-09-01T00:00:00+00:00"),
                );
                conn.execute(
                    &format!("UPDATE workflow_runs SET {column} = ?1 WHERE id = ?2"),
                    params![id, child],
                )
                .unwrap();
            } else {
                reference(&conn, table, column, &id);
            }
            referenced.push(id);
        }

        let trimmed = compact_all(&conn);

        // KT-2142 — a finished parent and a run a link-only row names keep
        // the link, not the outputs.
        let link_only: Vec<String> = LINK_ONLY_COLUMNS
            .iter()
            .map(|(table, column)| format!("ref-{table}-{column}"))
            .collect();
        let referenced: Vec<String> = referenced
            .into_iter()
            .filter(|id| !link_only.contains(id))
            .collect();
        let expected: Vec<String> = ["plain", "plain-failed", "sub-of-done", "parent-done"]
            .iter()
            .map(|id| id.to_string())
            .chain(link_only)
            .collect();
        assert_eq!(trimmed, expected.len());
        for id in &expected {
            assert!(compacted(&conn, id), "{id} is trimmed");
        }
        let link: Option<String> = conn
            .query_row(
                "SELECT parent_run_id FROM workflow_runs WHERE id = 'sub-of-done'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(link.as_deref(), Some("parent-done"), "the link stays");
        for id in [
            "recent",
            "running",
            "interrupted",
            "waiting",
            "worktree",
            "batch",
            "compare",
            "waiting-parent",
            "child-of-waiting",
        ]
        .iter()
        .map(|id| id.to_string())
        .chain(referenced)
        {
            assert!(!compacted(&conn, &id), "{id} is left alone");
        }
        let untouched: String = conn
            .query_row(
                "SELECT step_results_json FROM workflow_runs WHERE id = 'compare'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(untouched.contains(&"x".repeat(50_000)));
    }

    #[test]
    fn the_shared_run_card_every_run_has_does_not_protect_it() {
        let conn = db();
        run(&conn, "carded", "Success", "linear", Some(OLD));
        reference(&conn, "shared_runs", "id", "carded");
        assert_eq!(compact_all(&conn), 1);
        assert!(compacted(&conn, "carded"));
    }

    #[test]
    fn a_run_s_own_pins_do_not_protect_it_and_go_with_it() {
        let conn = db();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        run(&conn, "pinned", "Success", "linear", Some(OLD));
        run(&conn, "pinned-noop", "Success", "linear", Some(OLD));
        conn.execute(
            "UPDATE workflow_runs SET outcome = 'no_op' WHERE id = 'pinned-noop'",
            [],
        )
        .unwrap();
        for id in ["pinned", "pinned-noop"] {
            for (table, column) in OWNED_COLUMNS {
                reference(&conn, table, column, id);
            }
        }
        assert_eq!(compact_all(&conn), 2);
        let everywhere = WorkflowScope::Except(Vec::new());
        for class in [RunClass::Success, RunClass::NoOp] {
            assert_eq!(
                delete_runs_chunk(&conn, class, &everywhere, CUTOFF, CHUNK_ROWS).unwrap(),
                1,
                "{class:?}"
            );
        }
        for (table, column) in OWNED_COLUMNS {
            let left: i64 = conn
                .query_row(
                    &format!("SELECT COUNT(*) FROM {table} WHERE {column} LIKE 'pinned%'"),
                    [],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(left, 0, "{table}.{column} is deleted with its run");
        }
    }

    #[test]
    fn a_trimmed_run_keeps_its_steps_and_metadata() {
        let conn = db();
        run(&conn, "plain", "Success", "linear", Some(OLD));
        compact_all(&conn);
        let (results, tokens, status, finished): (String, i64, String, String) = conn
            .query_row(
                "SELECT step_results_json, tokens_used, status, finished_at
                   FROM workflow_runs WHERE id = 'plain'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(
            (tokens, status.as_str(), finished.as_str()),
            (42, "Success", OLD)
        );
        let steps: Vec<crate::models::StepResult> = serde_json::from_str(&results).unwrap();
        assert_eq!(steps.len(), 2, "every step stays decodable");
        assert_eq!(steps[0].step_name, "Analyse 🚀");
        assert_eq!(steps[0].output, REMOVED_OUTPUT);
        assert_eq!(steps[0].tokens_used, Some(12));
        assert_eq!(steps[1].output, "", "an empty output stays empty");
        assert!(
            results.len() < 1_000,
            "the payload is gone: {} bytes",
            results.len()
        );
        assert_eq!(
            compact_all(&conn),
            0,
            "a trimmed run is not rewritten again"
        );
    }

    #[test]
    fn a_trimmed_run_loses_what_the_shadows_of_its_steps_answered() {
        let conn = db();
        run(&conn, "shadowed", "Success", "linear", Some(OLD));
        run(
            &conn,
            "recent",
            "Success",
            "linear",
            Some("2999-01-01T00:00:00+00:00"),
        );
        for run_id in ["shadowed", "recent"] {
            conn.execute(
                "INSERT INTO step_shadow_runs
                    (id, run_id, result_index, step_name, shadow_id, status, identity_json, output, started_at)
                 VALUES (?1, ?2, 0, 'review', 's', 'success', '{}', 'a long review', '2026-01-01T00:00:00+00:00')",
                params![format!("row-{run_id}"), run_id],
            )
            .unwrap();
        }
        compact_all(&conn);
        let output = |run_id: &str| -> String {
            conn.query_row(
                "SELECT output FROM step_shadow_runs WHERE run_id = ?1",
                params![run_id],
                |row| row.get(0),
            )
            .unwrap()
        };
        assert_eq!(output("shadowed"), REMOVED_OUTPUT);
        assert_eq!(
            output("recent"),
            "a long review",
            "a run inside its window keeps it"
        );
    }

    /// KT-1990 — a run a person made an Artifact from keeps its outputs and its
    /// row: retention would otherwise delete the run and leave its folder empty.
    #[test]
    fn a_run_with_an_artifact_of_its_step_executions_is_never_trimmed_nor_deleted() {
        let conn = db();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        run(&conn, "rendered", "Success", "linear", Some(OLD));
        run(&conn, "plain", "Success", "linear", Some(OLD));
        conn.execute_batch(
            "INSERT INTO live_pages (id, title, slug, current_revision_id, data_revision,
                                     created_at, updated_at, pinned, archived)
                 VALUES ('page', 'Jeu', 'jeu', 'rev', 0, '2026-01-02T00:00:00Z',
                         '2026-01-02T00:00:00Z', 0, 0);
             INSERT INTO step_execution_artifacts
                 (page_id, run_id, result_index, step_name, shadow_id, created_at)
                 VALUES ('page', 'rendered', 0, 'Analyse 🚀', 'qwen', '2026-01-02T00:00:00Z');",
        )
        .unwrap();
        assert_eq!(compact_all(&conn), 1);
        assert!(!compacted(&conn, "rendered"), "its outputs stay readable");
        let everywhere = WorkflowScope::Except(Vec::new());
        let deleted: usize = RunClass::ALL
            .iter()
            .map(|class| delete_runs_chunk(&conn, *class, &everywhere, CUTOFF, CHUNK_ROWS).unwrap())
            .sum();
        assert_eq!(deleted, 1, "only the plain run goes");
        let left: Vec<String> = conn
            .prepare("SELECT id FROM workflow_runs ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(left, ["rendered"]);
        let artifacts: i64 = conn
            .query_row("SELECT COUNT(*) FROM step_execution_artifacts", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(artifacts, 1, "the Artifact keeps its link");
    }

    #[test]
    fn the_trim_works_in_bounded_chunks() {
        // KT-984 DAT-3 — one unbounded DELETE held the write connection.
        let conn = db();
        for index in 0..(CHUNK_ROWS * 2 + 3) {
            run(
                &conn,
                &format!("run-{index:03}"),
                "Success",
                "linear",
                Some(OLD),
            );
        }
        assert_eq!(
            compact_run_payloads_chunk(&conn, CUTOFF, CHUNK_ROWS).unwrap(),
            CHUNK_ROWS
        );
        assert_eq!(
            compact_run_payloads_chunk(&conn, CUTOFF, CHUNK_ROWS).unwrap(),
            CHUNK_ROWS
        );
        assert_eq!(
            compact_run_payloads_chunk(&conn, CUTOFF, CHUNK_ROWS).unwrap(),
            3
        );
        assert_eq!(
            compact_run_payloads_chunk(&conn, CUTOFF, CHUNK_ROWS).unwrap(),
            0
        );
    }

    #[test]
    fn invalid_step_json_becomes_an_empty_list() {
        let conn = db();
        run(&conn, "corrupt", "Success", "linear", Some(OLD));
        conn.execute(
            "UPDATE workflow_runs SET step_results_json = '{not json' WHERE id = 'corrupt'",
            [],
        )
        .unwrap();
        compact_all(&conn);
        let results: String = conn
            .query_row(
                "SELECT step_results_json FROM workflow_runs WHERE id = 'corrupt'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(results, "[]");
    }

    #[test]
    fn opt_in_deletion_follows_the_same_rules() {
        let conn = db();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        run(&conn, "plain", "Success", "linear", Some(OLD));
        run(&conn, "compare", "Success", "compare", Some(OLD));
        run(&conn, "interrupted", "Interrupted", "linear", Some(OLD));
        conn.execute(
            "INSERT INTO compare_run_scopes (run_id, selection_key, created_at) VALUES ('compare', 'k', ?1)",
            [OLD],
        )
        .unwrap();
        let everywhere = WorkflowScope::Except(Vec::new());
        let deleted: usize = RunClass::ALL
            .iter()
            .map(|class| delete_runs_chunk(&conn, *class, &everywhere, CUTOFF, CHUNK_ROWS).unwrap())
            .sum();
        assert_eq!(deleted, 1);
        let left: Vec<String> = conn
            .prepare("SELECT id FROM workflow_runs ORDER BY id")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(left, ["compare", "interrupted"]);
        let scopes: i64 = conn
            .query_row("SELECT COUNT(*) FROM compare_run_scopes", [], |r| r.get(0))
            .unwrap();
        assert_eq!(scopes, 1, "the comparison scope survives");
    }

    #[test]
    fn candidates_are_found_without_reading_run_payloads() {
        // Every column the selection reads sits after step_results_json.
        let conn = db();
        let plan = crate::db::query_plan(&conn, &payload_candidates_sql());
        assert!(
            crate::db::table_reads_outside_index(&plan, &["run", "workflow_runs"]).is_empty(),
            "{plan:?}"
        );
        assert!(
            plan.iter()
                .any(|line| line.contains("idx_workflow_runs_payload_retention")),
            "{plan:?}"
        );
    }

    #[test]
    fn every_referencing_column_leads_an_index() {
        // Each chunk materialises one NOT IN list per column: without an index
        // that list reads the whole referencing table on the write connection.
        let conn = db();
        for (table, column) in REFERENCING_COLUMNS {
            let indexed: bool = conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM pragma_index_list(?1) il
                       JOIN pragma_index_info(il.name) ii
                      WHERE ii.seqno = 0 AND ii.name = ?2)",
                    [table, column],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(indexed, "{table}.{column} has no index led by it");
        }
    }

    #[test]
    fn a_chunk_reads_no_referencing_table_in_full() {
        let conn = db();
        let delete = format!(
            "SELECT run.id FROM workflow_runs run WHERE {} ORDER BY run.finished_at LIMIT ?2",
            eligible_runs("run")
        );
        let mut statements = vec![payload_candidates_sql(), delete];
        for class in RunClass::ALL {
            statements.push(delete_candidates_sql(
                class,
                &WorkflowScope::Except(Vec::new()),
            ));
            statements.push(delete_candidates_sql(
                class,
                &WorkflowScope::Only("wf".into()),
            ));
        }
        for sql in statements {
            let plan = crate::db::query_plan(&conn, &sql);
            for (table, _) in REFERENCING_COLUMNS {
                let full_reads: Vec<_> = plan
                    .iter()
                    .filter(|line| {
                        line.split_whitespace().nth(1) == Some(table) && !line.contains("INDEX")
                    })
                    .collect();
                assert!(full_reads.is_empty(), "{table}: {full_reads:?}");
            }
        }
    }

    #[test]
    fn every_referencing_column_exists() {
        let conn = db();
        for (table, column) in REFERENCING_COLUMNS {
            conn.prepare(&format!("SELECT {column} FROM {table} LIMIT 0"))
                .unwrap_or_else(|e| panic!("{table}.{column}: {e}"));
        }
    }

    #[test]
    fn every_foreign_key_to_workflow_runs_is_classified() {
        // A new foreign key to runs must be weighed and listed, never forgotten.
        let conn = db();
        let tables: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        for table in tables {
            let keys: Vec<(String, String)> = conn
                .prepare(&format!("PRAGMA foreign_key_list(\"{table}\")"))
                .unwrap()
                .query_map([], |row| {
                    Ok((row.get::<_, String>(2)?, row.get::<_, String>(3)?))
                })
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            for (parent, column) in keys {
                if parent != "workflow_runs" {
                    continue;
                }
                let known = REFERENCING_COLUMNS
                    .iter()
                    .chain(OWNED_COLUMNS)
                    .any(|(t, c)| *t == table && *c == column);
                assert!(
                    known,
                    "{table}.{column} references workflow_runs and is not classified"
                );
            }
        }
    }

    /// Every column of the row of `table` whose `column` is `value`, as text.
    fn row_of(conn: &Connection, table: &str, column: &str, value: &str) -> Vec<String> {
        let mut stmt = conn
            .prepare(&format!("SELECT * FROM {table} WHERE {column} = ?1"))
            .unwrap();
        let width = stmt.column_count();
        stmt.query_row([value], |row| {
            (0..width)
                .map(|i| Ok(format!("{:?}", row.get::<_, rusqlite::types::Value>(i)?)))
                .collect()
        })
        .unwrap()
    }

    /// KT-2142 — a Live Page renders from its publication and its points: the
    /// run they name loses its outputs, they keep every value they published.
    #[test]
    fn a_published_run_loses_its_outputs_and_the_page_keeps_what_it_published() {
        let conn = db();
        run(&conn, "published", "Success", "linear", Some(OLD));
        conn.execute_batch(
            "INSERT INTO live_pages (id, title, slug, current_revision_id, data_revision,
                                     created_at, updated_at, pinned, archived)
                 VALUES ('page', 'Météo', 'meteo', 'rev', 1, ?1, ?1, 0, 0);
             INSERT INTO live_page_datasets (id, page_id, name, kind, current_json, updated_at)
                 VALUES ('ds', 'page', 'etat', 'time_series', '{\"temp\": 21}', '2026-01-01');
             INSERT INTO live_page_dataset_points
                 (id, dataset_id, observed_at, payload_json, workflow_run_id, created_at)
                 VALUES ('point', 'ds', '2026-01-01', '{\"temp\": 21, \"ville\": \"Nantes\"}',
                         'published', '2026-01-01');
             INSERT INTO live_page_publications (id, page_id, data_revision, workflow_id,
                     workflow_run_id, datasets_json, changed_datasets_json,
                     unchanged_datasets_json, points_added, points_removed, published_at)
                 VALUES ('publication', 'page', 1, 'wf', 'published', '[\"etat\"]',
                         '[\"etat\"]', '[]', 1, 0, '2026-01-01T00:00:00Z');"
                .replace("?1", "'2026-01-01'")
                .as_str(),
        )
        .unwrap();
        let publication = row_of(&conn, "live_page_publications", "id", "publication");
        let point = row_of(&conn, "live_page_dataset_points", "id", "point");
        let dataset = row_of(&conn, "live_page_datasets", "id", "ds");

        assert_eq!(compact_all(&conn), 1);
        assert!(compacted(&conn, "published"), "its outputs are trimmed");
        assert_eq!(
            row_of(&conn, "live_page_publications", "id", "publication"),
            publication
        );
        assert_eq!(
            row_of(&conn, "live_page_dataset_points", "id", "point"),
            point
        );
        assert_eq!(row_of(&conn, "live_page_datasets", "id", "ds"), dataset);
        let everywhere = WorkflowScope::Except(Vec::new());
        let deleted: usize = RunClass::ALL
            .iter()
            .map(|class| delete_runs_chunk(&conn, *class, &everywhere, CUTOFF, CHUNK_ROWS).unwrap())
            .sum();
        assert_eq!(
            deleted, 0,
            "the publication still holds the row against deletion"
        );
    }

    fn started(conn: &Connection, id: &str, workflow: &str, started_at: &str) {
        run(conn, id, "Success", "linear", Some(started_at));
        conn.execute(
            "UPDATE workflow_runs SET workflow_id = ?2, started_at = ?3 WHERE id = ?1",
            params![id, workflow, started_at],
        )
        .unwrap();
    }

    /// KT-2142 — the count rule: past the newest `keep` runs of a workflow,
    /// whatever their age, and nothing of another workflow.
    #[test]
    fn the_count_rule_trims_the_runs_past_the_newest_of_their_workflow() {
        let conn = db();
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
             VALUES ('other', 'other', '{\"type\":\"Cron\",\"schedule\":\"* * * * *\"}', '[]', ?1, ?1)",
            [OLD],
        )
        .unwrap();
        for day in 1..=5 {
            started(
                &conn,
                &format!("wf-{day}"),
                "wf",
                &format!("2026-09-0{day}T00:00:00+00:00"),
            );
            started(
                &conn,
                &format!("other-{day}"),
                "other",
                &format!("2026-09-0{day}T00:00:00+00:00"),
            );
        }
        assert_eq!(keep_last_boundary(&conn, "wf", 0).unwrap(), None, "0 = off");
        assert_eq!(
            keep_last_boundary(&conn, "wf", 9).unwrap(),
            None,
            "fewer runs"
        );
        let boundary = keep_last_boundary(&conn, "wf", 3).unwrap().unwrap();
        assert_eq!(boundary, "2026-09-03T00:00:00+00:00");
        let now = "2999-01-01T00:00:00+00:00";
        assert_eq!(
            compact_workflow_payloads_chunk(&conn, "wf", now, &boundary, CHUNK_ROWS).unwrap(),
            2
        );
        for day in 1..=5 {
            assert_eq!(compacted(&conn, &format!("wf-{day}")), day < 3, "wf-{day}");
            assert!(!compacted(&conn, &format!("other-{day}")), "other-{day}");
        }
        assert_eq!(scheduled_workflow_ids(&conn).unwrap(), ["other"]);
    }

    #[test]
    fn a_workflow_s_candidates_are_found_without_reading_run_payloads() {
        let conn = db();
        let plan = crate::db::query_plan(&conn, &workflow_payload_candidates_sql());
        assert!(
            crate::db::table_reads_outside_index(&plan, &["run", "mine", "workflow_runs"])
                .is_empty(),
            "{plan:?}"
        );
    }

    /// KT-2142 — an Interrupted run nothing can resume is settled as Failed
    /// with the reason; one that can still resume is left alone.
    #[test]
    fn an_old_interrupted_run_nothing_can_resume_is_settled() {
        let conn = db();
        let recent = "2026-09-01T00:00:00+00:00";
        run(&conn, "batch", "Interrupted", "batch", Some(OLD));
        run(&conn, "gone", "Interrupted", "linear", Some(OLD));
        conn.execute("UPDATE workflow_runs SET step_results_json=json_set(step_results_json,'$[#-1].status','Running') WHERE id='gone'", []).unwrap();
        run(&conn, "kept-tree", "Interrupted", "linear", Some(OLD));
        run(&conn, "in-place", "Interrupted", "linear", Some(OLD));
        run(&conn, "young", "Interrupted", "batch", Some(recent));
        run(&conn, "ended-parent", "Success", "linear", Some(OLD));
        run(
            &conn,
            "orphan-child",
            "Interrupted",
            "subworkflow",
            Some(OLD),
        );
        run(
            &conn,
            "waiting-parent",
            "Interrupted",
            "linear",
            Some(recent),
        );
        run(
            &conn,
            "waiting-child",
            "Interrupted",
            "subworkflow",
            Some(OLD),
        );
        let kept = tempfile::TempDir::new().unwrap();
        for (id, path) in [
            ("gone", "/nowhere/.kronn/worktrees/gone".to_string()),
            ("kept-tree", kept.path().display().to_string()),
        ] {
            conn.execute(
                "UPDATE workflow_runs SET workspace_path = ?2 WHERE id = ?1",
                params![id, path],
            )
            .unwrap();
        }
        for (child, parent) in [
            ("orphan-child", "ended-parent"),
            ("waiting-child", "waiting-parent"),
        ] {
            conn.execute(
                "UPDATE workflow_runs SET parent_run_id = ?2 WHERE id = ?1",
                params![child, parent],
            )
            .unwrap();
        }

        let ids =
            |found: Vec<AbandonedRun>| -> Vec<String> { found.into_iter().map(|r| r.id).collect() };
        assert_eq!(
            ids(abandoned_interrupted_runs(&conn, CUTOFF, None).unwrap()),
            ["batch", "gone", "orphan-child"],
            "kept-tree, in-place, young and waiting-child can still resume"
        );
        let found = abandoned_interrupted_runs(&conn, CUTOFF, Some(CUTOFF)).unwrap();
        assert_eq!(
            ids(found.clone()),
            ["batch", "gone", "in-place", "orphan-child"]
        );

        for run in &found {
            assert!(settle_abandoned_run(&conn, run).unwrap());
            assert!(!settle_abandoned_run(&conn, run).unwrap(), "settled once");
        }
        let (status, steps): (String, String) = conn
            .query_row(
                "SELECT status, step_results_json FROM workflow_runs WHERE id = 'gone'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "Failed");
        let steps: Vec<crate::models::StepResult> = serde_json::from_str(&steps).unwrap();
        assert_eq!(steps[0].status, crate::models::RunStatus::Success);
        assert_eq!(steps[1].status, crate::models::RunStatus::Interrupted);
        let card = crate::db::shared_runs::get(&conn, "gone")
            .unwrap()
            .unwrap()
            .result
            .unwrap();
        assert_eq!(card["progress"]["completed"], 1);
        assert!(card["progress"]["current_label"].is_null());
        let stop = steps
            .last()
            .unwrap()
            .terminal_stop
            .clone()
            .unwrap_or_default();
        assert!(
            stop.contains("worktree /nowhere/.kronn/worktrees/gone is gone"),
            "{stop}"
        );
        assert_eq!(
            compact_all(&conn),
            4,
            "the settled plain runs and the ended parent are trimmed"
        );
        for id in ["gone", "in-place", "orphan-child", "ended-parent"] {
            assert!(compacted(&conn, id), "{id}");
        }
        assert!(!compacted(&conn, "kept-tree"));
        assert!(
            !compacted(&conn, "batch"),
            "a batch keeps its rated outputs"
        );
    }

    /// KT-2142 — the disk report names who fills the base and what retention
    /// cannot reach.
    #[test]
    fn the_report_names_the_heaviest_workflows_and_what_holds_runs() {
        let conn = db();
        run(&conn, "plain", "Success", "linear", Some(OLD));
        run(&conn, "running", "Running", "linear", None);
        run(&conn, "rated", "Success", "batch", Some(OLD));
        run(&conn, "discussed", "Success", "linear", Some(OLD));
        reference(&conn, "discussions", "workflow_run_id", "discussed");
        compact_all(&conn);
        let largest = largest_workflows(&conn, 5).unwrap();
        assert_eq!(largest.len(), 1);
        assert_eq!(
            (
                largest[0].workflow_id.as_str(),
                largest[0].runs,
                largest[0].compacted_runs
            ),
            ("wf", 4, 1)
        );
        assert_eq!(largest[0].workflow_name.as_deref(), Some("Revue é"));
        assert!(largest[0].bytes > 150_000, "{largest:?}");
        let mut holds: Vec<(String, u64)> = retention_holds(&conn)
            .unwrap()
            .into_iter()
            .map(|hold| (hold.reason, hold.runs))
            .collect();
        holds.sort();
        assert_eq!(
            holds,
            [
                ("not_finished".to_string(), 1),
                ("rated".to_string(), 1),
                ("referenced:discussions.workflow_run_id".to_string(), 1),
            ]
        );
    }

    #[test]
    fn cutoff_is_comparable_with_stored_timestamps() {
        let now = DateTime::parse_from_rfc3339("2026-10-05T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(cutoff(now, 30), "2026-09-05T12:00:00+00:00");
    }

    /// KT-2088 — a resumable failure A protects its child B, not B's child C.
    /// C's result already lives in B's saved result, which A's resume replays:
    /// compacting C leaves B whole.
    #[test]
    fn a_resumable_failure_protects_its_children_not_grandchildren() {
        let conn = db();
        run(&conn, "a", "Failed", "linear", Some(OLD));
        run(&conn, "b", "Success", "subworkflow", Some(OLD));
        run(&conn, "c", "Success", "subworkflow", Some(OLD));
        conn.execute_batch(
            "UPDATE workflow_runs SET parent_run_id = 'a' WHERE id = 'b';
             UPDATE workflow_runs SET parent_run_id = 'b' WHERE id = 'c';",
        )
        .unwrap();
        crate::db::workflow_run_pins::mark_resumable_failure(&conn, "a").unwrap();
        let results = |id: &str| -> String {
            conn.query_row(
                "SELECT step_results_json FROM workflow_runs WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
        };
        let (a, b) = (results("a"), results("b"));

        assert_eq!(compact_run_payloads_chunk(&conn, CUTOFF, 10).unwrap(), 1);
        assert_eq!(results("a"), a, "the resumable failure is whole");
        assert_eq!(
            results("b"),
            b,
            "the saved result its resume replays is whole"
        );
        assert!(
            results("c").contains(REMOVED_OUTPUT),
            "the grandchild is trimmed"
        );
    }
}
