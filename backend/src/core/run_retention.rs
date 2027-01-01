//! KT-984 — periodic run retention. A pass trims the step outputs of old runs
//! and, when opted in, deletes old runs (`server.run_retention_days`). KT-1100
//! splits deletion by class: no-op runs go after [`DEFAULT_NO_OP_RETENTION_HOURS`],
//! and a workflow's own retention overrides each global window.
//!
//! KT-2142 — the trim follows three rules, whichever comes first: the user's
//! window (`server.run_payload_retention_days`, every plain run) and, for the
//! scheduled workflows, the last N runs (`run_payload_keep_last_runs`) and an
//! age (`run_payload_scheduled_days`), both on by default. Interrupted runs
//! nothing can resume are settled first, so they are trimmed too. After the
//! pass, the freed pages go back to the filesystem (`core::db_reclaim`).
//!
//! All go through `db::run_retention`, in chunks, pausing between them so the
//! shared write connection keeps serving requests. Never at boot: the first
//! pass waits. Spawned in BOTH binaries (`backend/src/main.rs` and
//! `desktop/src-tauri/src/main.rs`) through [`spawn`].
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{DateTime, Utc};
use tokio::sync::RwLock;

use crate::core::db_reclaim::{self, PageState};
use crate::db::run_retention::{
    abandoned_interrupted_runs, compact_run_payloads_chunk, compact_workflow_payloads_chunk,
    cutoff, cutoff_hours, delete_runs_chunk, keep_last_boundary, scheduled_workflow_ids,
    settle_abandoned_run, workflow_retentions, RunClass, WorkflowScope, CHUNK_ROWS,
};
use crate::db::Database;
use crate::models::{AppConfig, ServerConfig, WorkflowRetention};

/// How long a run that changed nothing is kept unless its workflow says
/// otherwise.
pub const DEFAULT_NO_OP_RETENTION_HOURS: u32 = 24;

/// KT-2142 — an Interrupted run is judged abandoned only past this age.
pub const ABANDONED_AFTER_DAYS: u32 = 7;

const FIRST_PASS_DELAY: Duration = Duration::from_secs(10 * 60);
const PASS_INTERVAL: Duration = Duration::from_secs(6 * 3600);
const CHUNK_PAUSE: Duration = Duration::from_millis(200);

/// The global retention windows; zero disables one.
#[derive(Debug, Clone, Copy)]
pub struct RetentionDays {
    /// The user's window over every plain run, in days.
    pub payload: u32,
    /// Successful and failed runs, in days.
    pub delete: u32,
    /// Runs that changed nothing, in hours.
    pub no_op_hours: u32,
    /// Scheduled workflows: runs past the newest N are trimmed.
    pub scheduled_keep_last: u32,
    /// Scheduled workflows: runs finished more than N days ago are trimmed.
    pub scheduled_days: u32,
    /// `server.interrupted_worktree_ttl_days`: past it, an Interrupted run
    /// without a worktree is abandoned too (`0` = never).
    pub interrupted_ttl_days: u32,
    /// Revisions each workflow keeps (`0` = all).
    pub revisions_kept: u32,
    /// Revisions each Artifact without a limit of its own keeps (`0` = all).
    pub page_revisions_kept: u32,
}

impl RetentionDays {
    /// Every rule off.
    pub const OFF: RetentionDays = RetentionDays {
        payload: 0,
        delete: 0,
        no_op_hours: 0,
        scheduled_keep_last: 0,
        scheduled_days: 0,
        interrupted_ttl_days: 0,
        revisions_kept: 0,
        page_revisions_kept: 0,
    };

    pub fn from_config(server: &ServerConfig) -> Self {
        Self {
            payload: server.run_payload_retention_days,
            delete: server.run_retention_days,
            no_op_hours: DEFAULT_NO_OP_RETENTION_HOURS,
            scheduled_keep_last: server.run_payload_keep_last_runs,
            scheduled_days: server.run_payload_scheduled_days,
            interrupted_ttl_days: server.interrupted_worktree_ttl_days,
            revisions_kept: server.workflow_revisions_kept,
            page_revisions_kept: server.page_revisions_kept,
        }
    }
}

/// What one pass did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PassReport {
    pub trimmed: usize,
    /// Every deleted run, no-op ones included.
    pub deleted: usize,
    pub deleted_no_op: usize,
    /// Abandoned Interrupted runs settled as Failed.
    pub settled: usize,
}

/// KT-2142 — where the retention and reclaim work stands, for the disk report.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, ts_rs::TS)]
#[ts(export)]
pub struct RetentionProgress {
    pub running: bool,
    /// `settling`, `compacting`, `deleting`, `reclaiming` or `vacuuming`.
    pub phase: Option<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub settled: u64,
    pub compacted: u64,
    pub deleted: u64,
    pub reclaimed_bytes: u64,
    /// While `vacuuming`: how long the rewrite should take.
    pub estimate_secs: Option<u64>,
    pub finished_at: Option<DateTime<Utc>>,
    pub error: Option<String>,
    /// Why the last run left free pages in the file.
    pub note: Option<String>,
}

static PROGRESS: Mutex<RetentionProgress> = Mutex::new(RetentionProgress {
    running: false,
    phase: None,
    started_at: None,
    settled: 0,
    compacted: 0,
    deleted: 0,
    reclaimed_bytes: 0,
    estimate_secs: None,
    finished_at: None,
    error: None,
    note: None,
});

fn update(change: impl FnOnce(&mut RetentionProgress)) {
    let mut progress = PROGRESS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    change(&mut progress);
}

/// The current or last retention run.
pub fn progress() -> RetentionProgress {
    PROGRESS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// Claim the single retention run; `false` when one is already going.
fn try_start() -> bool {
    let mut progress = PROGRESS
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if progress.running {
        return false;
    }
    *progress = RetentionProgress {
        running: true,
        started_at: Some(Utc::now()),
        ..RetentionProgress::default()
    };
    true
}

fn phase(name: &str) {
    update(|p| {
        p.phase = Some(name.to_string());
        p.estimate_secs = None;
    });
}

/// A window in hours: no-op runs count in hours, the others in days.
fn window_hours(class: RunClass, global: RetentionDays, own: Option<&WorkflowRetention>) -> u32 {
    let days = |value: u32| value.saturating_mul(24);
    match class {
        RunClass::NoOp => own
            .and_then(|r| r.no_op_hours)
            .unwrap_or(global.no_op_hours),
        RunClass::Success => days(own.and_then(|r| r.success_days).unwrap_or(global.delete)),
        RunClass::Failure => days(own.and_then(|r| r.failure_days).unwrap_or(global.delete)),
    }
}

fn overrides(class: RunClass, retention: &WorkflowRetention) -> bool {
    match class {
        RunClass::NoOp => retention.no_op_hours.is_some(),
        RunClass::Success => retention.success_days.is_some(),
        RunClass::Failure => retention.failure_days.is_some(),
    }
}

/// Repeat `chunk` until it returns fewer than [`CHUNK_ROWS`], releasing the
/// write connection for `pause` between two chunks.
async fn drain<F>(db: &Database, cutoff: String, pause: Duration, chunk: F) -> anyhow::Result<usize>
where
    F: Fn(&rusqlite::Connection, &str, usize) -> anyhow::Result<usize> + Clone + Send + 'static,
{
    let mut total = 0;
    loop {
        let cutoff = cutoff.clone();
        let chunk = chunk.clone();
        let changed = db
            .with_conn(move |conn| chunk(conn, &cutoff, CHUNK_ROWS))
            .await?;
        total += changed;
        if changed < CHUNK_ROWS {
            return Ok(total);
        }
        tokio::time::sleep(pause).await;
    }
}

/// [`drain`] for compaction, counting into the progress as it goes.
async fn drain_compaction<F>(
    db: &Database,
    cutoff: String,
    pause: Duration,
    chunk: F,
) -> anyhow::Result<usize>
where
    F: Fn(&rusqlite::Connection, &str, usize) -> anyhow::Result<usize> + Clone + Send + 'static,
{
    drain(db, cutoff, pause, move |conn, cutoff, limit| {
        let changed = chunk(conn, cutoff, limit)?;
        update(|p| p.compacted += changed as u64);
        Ok(changed)
    })
    .await
}

/// Settle the Interrupted runs nothing can resume any more.
async fn settle_abandoned(db: &Database, days: RetentionDays) -> anyhow::Result<usize> {
    let now = Utc::now();
    let bound = cutoff(now, ABANDONED_AFTER_DAYS);
    let resumable = (days.interrupted_ttl_days > 0)
        .then(|| cutoff(now, days.interrupted_ttl_days.max(ABANDONED_AFTER_DAYS)));
    db.with_conn(move |conn| {
        let mut settled = 0;
        for run in abandoned_interrupted_runs(conn, &bound, resumable.as_deref())? {
            if settle_abandoned_run(conn, &run)? {
                settled += 1;
            }
        }
        Ok(settled)
    })
    .await
}

/// One retention pass.
pub async fn run_pass(
    db: &Database,
    days: RetentionDays,
    pause: Duration,
) -> anyhow::Result<PassReport> {
    let now = Utc::now();
    let mut report = PassReport::default();
    phase("settling");
    report.settled = settle_abandoned(db, days).await?;
    update(|p| p.settled = report.settled as u64);

    phase("compacting");
    if days.payload > 0 {
        report.trimmed += drain_compaction(
            db,
            cutoff(now, days.payload),
            pause,
            compact_run_payloads_chunk,
        )
        .await?;
    }
    if days.scheduled_days > 0 || days.scheduled_keep_last > 0 {
        let scheduled = db.with_conn(scheduled_workflow_ids).await?;
        for workflow_id in scheduled {
            if days.scheduled_days > 0 {
                let id = workflow_id.clone();
                report.trimmed += drain_compaction(
                    db,
                    cutoff(now, days.scheduled_days),
                    pause,
                    move |conn, cutoff, limit| {
                        compact_workflow_payloads_chunk(conn, &id, cutoff, "9999", limit)
                    },
                )
                .await?;
            }
            let keep = days.scheduled_keep_last;
            let id = workflow_id.clone();
            let boundary = db
                .with_conn(move |conn| keep_last_boundary(conn, &id, keep))
                .await?;
            if let Some(boundary) = boundary {
                let id = workflow_id.clone();
                report.trimmed +=
                    drain_compaction(db, now.to_rfc3339(), pause, move |conn, cutoff, limit| {
                        compact_workflow_payloads_chunk(conn, &id, cutoff, &boundary, limit)
                    })
                    .await?;
            }
        }
    }

    phase("deleting");
    let retentions = db.with_conn(workflow_retentions).await?;
    for class in RunClass::ALL {
        let mut own_ids = Vec::new();
        let mut deleted = 0;
        for (id, retention) in retentions.iter().filter(|(_, r)| overrides(class, r)) {
            own_ids.push(id.clone());
            let hours = window_hours(class, days, Some(retention));
            if hours > 0 {
                let scope = WorkflowScope::Only(id.clone());
                deleted += drain_class(db, class, scope, cutoff_hours(now, hours), pause).await?;
            }
        }
        let hours = window_hours(class, days, None);
        if hours > 0 {
            let scope = WorkflowScope::Except(own_ids);
            deleted += drain_class(db, class, scope, cutoff_hours(now, hours), pause).await?;
        }
        report.deleted += deleted;
        if class == RunClass::NoOp {
            report.deleted_no_op = deleted;
        }
    }
    update(|p| p.deleted = report.deleted as u64);
    // After the runs: a revision is kept for the runs that executed it.
    if days.revisions_kept > 0 {
        db.with_conn(move |conn| crate::db::workflow_revisions::prune(conn, days.revisions_kept))
            .await?;
    }
    // An Artifact may have a limit when the setting has none.
    if let Err(error) = prune_page_revisions(db, days.page_revisions_kept).await {
        tracing::warn!("Older revisions of Artifacts were not removed: {error:#}");
    }
    Ok(report)
}

/// KT-2772. Applies to every Artifact its own limit, else `default`. One transaction each.
pub async fn prune_page_revisions(db: &Database, default: u32) -> anyhow::Result<usize> {
    use crate::db::page_history;
    let pages = db.with_read_conn(page_history::own_limits).await?;
    let mut gone = 0;
    for (id, own) in pages {
        if own.unwrap_or(default) == 0 {
            continue;
        }
        let root = crate::core::asset_store::root()?;
        let apply = move |conn: &_| page_history::apply(conn, &root, &id, default);
        gone += db.with_conn(apply).await?;
    }
    Ok(gone)
}

async fn drain_class(
    db: &Database,
    class: RunClass,
    scope: WorkflowScope,
    cutoff: String,
    pause: Duration,
) -> anyhow::Result<usize> {
    drain(db, cutoff, pause, move |conn, cutoff, limit| {
        delete_runs_chunk(conn, class, &scope, cutoff, limit)
    })
    .await
}

/// Give the freed pages back: in steps on an incremental base; otherwise one
/// `VACUUM` (which makes it incremental) when a lot is free or when `force`.
/// What stays in the file and why goes to the progress note.
pub async fn reclaim(db: &Database, pause: Duration, force: bool) -> anyhow::Result<u64> {
    if db.path().to_string_lossy() == ":memory:" {
        return Ok(0);
    }
    let state = db.with_conn(PageState::read).await?;
    if state.incremental() {
        if state.free_pages == 0 {
            return Ok(0);
        }
        phase("reclaiming");
        return db_reclaim::incremental_reclaim(db, pause).await;
    }
    if !force && !state.freed_a_lot() {
        return Ok(0);
    }
    phase("vacuuming");
    update(|p| p.estimate_secs = Some(state.vacuum_estimate_secs()));
    match db_reclaim::compact_database(db).await {
        Ok(done) => Ok(done.file_bytes_before.saturating_sub(done.file_bytes_after)),
        Err(error) => {
            let note = format!(
                "{} MB stay free inside the file: {error}",
                state.free_bytes() / (1024 * 1024)
            );
            tracing::warn!(target: "run_retention", "{note}");
            update(|p| p.note = Some(note));
            Ok(0)
        }
    }
}

/// A pass then the reclaim, recorded in [`progress`]. `None` when a run is
/// already going.
pub(crate) async fn run_maintenance(
    db: &Database,
    days: RetentionDays,
    pause: Duration,
    force_vacuum: bool,
) -> Option<anyhow::Result<PassReport>> {
    if !try_start() {
        return None;
    }
    Some(run_claimed(db, days, pause, force_vacuum).await)
}

/// The body of [`run_maintenance`], once [`try_start`] claimed the run.
async fn run_claimed(
    db: &Database,
    days: RetentionDays,
    pause: Duration,
    force_vacuum: bool,
) -> anyhow::Result<PassReport> {
    let result = async {
        let report = run_pass(db, days, pause).await?;
        let reclaimed = reclaim(db, pause, force_vacuum).await?;
        update(|p| p.reclaimed_bytes = reclaimed);
        Ok(report)
    }
    .await;
    update(|p| {
        p.running = false;
        p.phase = None;
        p.estimate_secs = None;
        p.finished_at = Some(Utc::now());
        p.error = result.as_ref().err().map(|e| format!("{e:#}"));
    });
    result
}

fn log_report(report: &PassReport) {
    if *report == PassReport::default() {
        return;
    }
    let progress = progress();
    tracing::info!(
        target: "run_retention",
        "run retention: settled {} abandoned run(s), trimmed the step outputs of {} run(s), deleted {} run(s) ({} without changes), gave {} MB back to the disk",
        report.settled,
        report.trimmed,
        report.deleted,
        report.deleted_no_op,
        progress.reclaimed_bytes / (1024 * 1024)
    );
}

/// KT-2142 — "Compact now": a pass and a reclaim right away, in the
/// background. `false` when one is already going.
pub(crate) fn spawn_now(db: Arc<Database>, config: Arc<RwLock<AppConfig>>) -> bool {
    if !try_start() {
        return false;
    }
    tokio::spawn(async move {
        let days = RetentionDays::from_config(&config.read().await.server);
        match run_claimed(&db, days, CHUNK_PAUSE, true).await {
            Ok(report) => log_report(&report),
            Err(e) => tracing::warn!(target: "run_retention", "compaction failed: {e:#}"),
        }
    });
    true
}

/// Start the periodic pass. The settings are read again before each pass, so
/// a change in Settings applies at the next one.
pub fn spawn(db: Arc<Database>, config: Arc<RwLock<AppConfig>>) {
    tokio::spawn(async move {
        crate::core::disk_usage::set_step_output_max_kib(
            config.read().await.server.run_step_output_max_kib,
        );
        tokio::time::sleep(FIRST_PASS_DELAY).await;
        let mut tick = tokio::time::interval(PASS_INTERVAL);
        loop {
            tick.tick().await;
            let days = RetentionDays::from_config(&config.read().await.server);
            match run_maintenance(&db, days, CHUNK_PAUSE, false).await {
                Some(Ok(report)) => log_report(&report),
                Some(Err(e)) => {
                    tracing::warn!(target: "run_retention", "run retention pass failed: {e:#}")
                }
                None => {}
            }
        }
    });
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    async fn seeded(runs: usize) -> Database {
        let db = Database::open_in_memory().unwrap();
        db.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES ('wf', 'wf', '\"Manual\"', '[]', '2026-01-01T00:00:00+00:00', '2026-01-01T00:00:00+00:00')",
                [],
            )?;
            let payload = serde_json::json!([{"step_name": "s", "status": "Success",
                "output": "o".repeat(20_000), "duration_ms": 1}])
            .to_string();
            for index in 0..runs {
                conn.execute(
                    "INSERT INTO workflow_runs (id, workflow_id, status, step_results_json,
                         started_at, finished_at, run_type)
                     VALUES (?1, 'wf', 'Success', ?2, '2026-01-01T00:00:00+00:00',
                             '2026-01-01T00:00:00+00:00', 'linear')",
                    rusqlite::params![format!("run-{index:03}"), payload],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
        db
    }

    async fn trimmed(db: &Database) -> i64 {
        db.with_conn(|conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM workflow_runs WHERE payload_compacted_at IS NOT NULL",
                [],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_pass_trims_every_eligible_run_and_reports_it() {
        let db = seeded(CHUNK_ROWS * 2 + 1).await;
        let report = run_pass(
            &db,
            RetentionDays {
                payload: 30,
                ..RetentionDays::OFF
            },
            Duration::ZERO,
        )
        .await
        .unwrap();
        assert_eq!(
            report,
            PassReport {
                trimmed: CHUNK_ROWS * 2 + 1,
                ..PassReport::default()
            }
        );
        let again = run_pass(
            &db,
            RetentionDays {
                payload: 30,
                ..RetentionDays::OFF
            },
            Duration::ZERO,
        )
        .await
        .unwrap();
        assert_eq!(again, PassReport::default());
    }

    #[tokio::test]
    async fn disabled_windows_touch_nothing() {
        let db = seeded(3).await;
        let report = run_pass(&db, RetentionDays::OFF, Duration::ZERO)
            .await
            .unwrap();
        assert_eq!(report, PassReport::default());
        assert_eq!(trimmed(&db).await, 0);
    }

    #[tokio::test]
    async fn other_requests_are_served_between_two_chunks() {
        // KT-984 DAT-3 — one statement held the write connection for the
        // whole purge.
        let total = CHUNK_ROWS * 3;
        let db = Arc::new(seeded(total).await);
        let pass = {
            let db = db.clone();
            tokio::spawn(async move {
                run_pass(
                    &db,
                    RetentionDays {
                        payload: 30,
                        ..RetentionDays::OFF
                    },
                    Duration::from_millis(80),
                )
                .await
            })
        };
        let mut seen = Vec::new();
        while !pass.is_finished() {
            seen.push(trimmed(&db).await);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        pass.await.unwrap().unwrap();
        assert!(
            seen.iter().any(|&count| count > 0 && count < total as i64),
            "a request ran between chunks: {seen:?}"
        );
        assert_eq!(trimmed(&db).await, total as i64);
    }

    // ─── KT-1100 — per-class and per-workflow deletion ───────────────────

    const GLOBAL: RetentionDays = RetentionDays {
        no_op_hours: DEFAULT_NO_OP_RETENTION_HOURS,
        ..RetentionDays::OFF
    };

    /// Runs of `workflow` finished `age_hours` ago; `outcome` NULL when `None`.
    async fn runs(
        db: &Database,
        workflow: &str,
        retention: Option<WorkflowRetention>,
        rows: &[(&str, &str, Option<&str>, i64)],
    ) {
        let workflow = workflow.to_string();
        let rows: Vec<(String, String, Option<String>, i64)> = rows
            .iter()
            .map(|(id, status, outcome, age)| {
                (
                    id.to_string(),
                    status.to_string(),
                    outcome.map(str::to_string),
                    *age,
                )
            })
            .collect();
        db.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at,
                     retention_json)
                 VALUES (?1, ?1, '\"Manual\"', '[]', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', ?2)",
                rusqlite::params![
                    workflow,
                    retention.map(|r| serde_json::to_string(&r).unwrap())
                ],
            )?;
            for (id, status, outcome, age) in rows {
                let finished = (chrono::Utc::now() - chrono::Duration::hours(age)).to_rfc3339();
                conn.execute(
                    "INSERT INTO workflow_runs (id, workflow_id, status, step_results_json,
                         started_at, finished_at, run_type, outcome)
                     VALUES (?1, ?2, ?3, '[]', ?4, ?4, 'linear', ?5)",
                    rusqlite::params![id, workflow, status, finished, outcome],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
    }

    async fn left(db: &Database) -> Vec<String> {
        db.with_conn(|conn| {
            Ok(conn
                .prepare("SELECT id FROM workflow_runs ORDER BY id")?
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?)
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn an_old_no_op_run_goes_while_a_success_of_the_same_age_stays() {
        let db = Database::open_in_memory().unwrap();
        runs(
            &db,
            "wf",
            None,
            &[
                ("noop-old", "Success", Some("no_op"), 30),
                ("noop-recent", "Success", Some("no_op"), 2),
                ("success-old", "Success", Some("changed"), 30),
                ("unclassified-old", "Success", None, 30),
                ("failed-old", "Failed", None, 30),
            ],
        )
        .await;
        // Every run has its pinned definitions: they go with it, never hold it.
        db.with_conn(|conn| {
            for run in ["noop-old", "success-old"] {
                conn.execute(
                    "INSERT INTO workflow_run_pins (run_id, kind, resource_id, content_json)
                     VALUES (?1, 'run', 'wf', '{}')",
                    [run],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
        let report = run_pass(&db, GLOBAL, Duration::ZERO).await.unwrap();
        assert_eq!(report.deleted_no_op, 1);
        assert_eq!(report.deleted, 1);
        assert_eq!(
            left(&db).await,
            [
                "failed-old",
                "noop-recent",
                "success-old",
                "unclassified-old"
            ]
        );
        let pinned: Vec<String> = db
            .with_conn(|conn| {
                Ok(conn
                    .prepare("SELECT run_id FROM workflow_run_pins")?
                    .query_map([], |row| row.get(0))?
                    .collect::<rusqlite::Result<Vec<String>>>()?)
            })
            .await
            .unwrap();
        assert_eq!(pinned, ["success-old"]);
    }

    #[tokio::test]
    async fn a_workflow_retention_overrides_the_global_one() {
        let db = Database::open_in_memory().unwrap();
        // Global: no-op 24 h, everything else kept (KT-984 deletion off).
        runs(
            &db,
            "short",
            Some(WorkflowRetention {
                no_op_hours: Some(1),
                success_days: Some(1),
                failure_days: None,
            }),
            &[
                ("short-noop", "Success", Some("no_op"), 3),
                ("short-success", "Success", Some("changed"), 30),
                ("short-failed", "Failed", None, 30),
            ],
        )
        .await;
        runs(
            &db,
            "keep",
            Some(WorkflowRetention {
                no_op_hours: Some(0),
                success_days: None,
                failure_days: None,
            }),
            &[("keep-noop", "Success", Some("no_op"), 24 * 400)],
        )
        .await;
        runs(
            &db,
            "plain",
            None,
            &[
                ("plain-noop", "Success", Some("no_op"), 3),
                ("plain-success", "Success", Some("changed"), 30),
            ],
        )
        .await;
        run_pass(&db, GLOBAL, Duration::ZERO).await.unwrap();
        assert_eq!(
            left(&db).await,
            ["keep-noop", "plain-noop", "plain-success", "short-failed"]
        );

        // With a global deletion window, a workflow's `0` still keeps its runs.
        let db = Database::open_in_memory().unwrap();
        runs(
            &db,
            "forever",
            Some(WorkflowRetention {
                no_op_hours: None,
                success_days: Some(0),
                failure_days: Some(0),
            }),
            &[
                ("forever-success", "Success", Some("changed"), 24 * 40),
                ("forever-failed", "Failed", None, 24 * 40),
            ],
        )
        .await;
        runs(
            &db,
            "global",
            None,
            &[("global-success", "Success", None, 24 * 40)],
        )
        .await;
        let global = RetentionDays {
            delete: 30,
            ..GLOBAL
        };
        run_pass(&db, global, Duration::ZERO).await.unwrap();
        assert_eq!(left(&db).await, ["forever-failed", "forever-success"]);
    }

    #[tokio::test]
    async fn a_kept_worktree_or_a_changed_publication_keeps_a_no_op_run() {
        let db = Database::open_in_memory().unwrap();
        runs(
            &db,
            "wf",
            None,
            &[
                ("worktree", "Success", Some("no_op"), 48),
                ("published-same", "Success", Some("no_op"), 48),
                ("published-changed", "Success", Some("no_op"), 48),
            ],
        )
        .await;
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE workflow_runs SET workspace_path = '/repo/.kronn/worktrees/kept'
                  WHERE id = 'worktree'",
                [],
            )?;
            conn.execute(
                "INSERT INTO live_pages(id, title, slug, created_at, updated_at)
                 VALUES ('page', 'Page', 'page', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [],
            )?;
            for (revision, id, run, changed) in [
                (1, "pub-same", "published-same", "[]"),
                (2, "pub-changed", "published-changed", "[\"etat\"]"),
            ] {
                conn.execute(
                    "INSERT INTO live_page_publications (id, page_id, data_revision, workflow_id,
                         workflow_run_id, datasets_json, changed_datasets_json,
                         unchanged_datasets_json, points_added, points_removed, published_at)
                     VALUES (?1, 'page', ?2, 'wf', ?3, '[\"etat\"]', ?4, '[]', 0, 0,
                             '2026-01-01T00:00:00Z')",
                    rusqlite::params![id, revision, run, changed],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
        run_pass(&db, GLOBAL, Duration::ZERO).await.unwrap();
        assert_eq!(left(&db).await, ["published-changed", "worktree"]);
        let orphaned: Option<String> = db
            .with_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT workflow_run_id FROM live_page_publications WHERE id = 'pub-same'",
                    [],
                    |row| row.get(0),
                )?)
            })
            .await
            .unwrap();
        assert_eq!(
            orphaned, None,
            "the publication stays, unlinked from the run"
        );
    }

    // ─── KT-2142 — protective defaults on an upgraded base ───────────────

    const HEAVY: usize = 100_000;

    fn heavy_steps() -> String {
        serde_json::json!([
            {"step_name": "collect", "status": "Success", "output": "c".repeat(HEAVY),
             "tokens_used": 5, "duration_ms": 10},
            {"step_name": "publish", "status": "Success", "output": "p".repeat(HEAVY),
             "tokens_used": 5, "duration_ms": 10}
        ])
        .to_string()
    }

    fn ago(days: i64, minutes: i64) -> String {
        (Utc::now() - chrono::Duration::days(days) - chrono::Duration::minutes(minutes))
            .to_rfc3339()
    }

    fn seed_run(
        conn: &rusqlite::Connection,
        id: &str,
        workflow: &str,
        status: &str,
        run_type: &str,
        at: &str,
    ) -> anyhow::Result<()> {
        conn.execute(
            "INSERT INTO workflow_runs (id, workflow_id, status, step_results_json, tokens_used,
                 started_at, finished_at, run_type)
             VALUES (?1, ?2, ?3, ?4, 10, ?5, ?5, ?6)",
            rusqlite::params![id, workflow, status, heavy_steps(), at, run_type],
        )?;
        Ok(())
    }

    fn compacted_ids(conn: &rusqlite::Connection) -> anyhow::Result<Vec<String>> {
        Ok(conn
            .prepare(
                "SELECT id FROM workflow_runs WHERE payload_compacted_at IS NOT NULL ORDER BY id",
            )?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?)
    }

    /// KT-2142 — the first pass after the upgrade, with the settings an
    /// existing install has (no new key, `run_payload_retention_days = 0`):
    /// a scheduled workflow keeps its last 50 runs and a month, an abandoned
    /// run is settled then trimmed, a parent and a published run are trimmed
    /// with their links kept, a manual workflow is left to the user's window,
    /// and the run summaries the UI reads still decode. "Compact now" then
    /// gives the space back and makes the base incremental.
    #[tokio::test]
    #[serial_test::serial(db_maintenance)]
    async fn the_first_pass_after_the_upgrade_trims_a_heavy_base_and_the_ui_still_reads_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = crate::core::db_reclaim::tests::legacy_base(&tmp.path().join("kronn.db")).await;
        db.with_conn(|conn| {
            conn.execute_batch(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES ('nightly', 'Veille nocturne', '{\"type\":\"Cron\",\"schedule\":\"0 3 * * *\"}',
                         '[]', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z'),
                        ('manual', 'Revue', '{\"type\":\"Manual\"}', '[]',
                         '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO live_pages (id, title, slug, current_revision_id, data_revision,
                                         created_at, updated_at, pinned, archived)
                     VALUES ('page', 'Tableau', 'tableau', 'rev', 1, '2026-01-01', '2026-01-01', 0, 0);",
            )?;
            // 55 recent runs: the 5 oldest are past the newest 50.
            for index in 0..55 {
                seed_run(conn, &format!("recent-{index:02}"), "nightly", "Success", "linear", &ago(1, index))?;
            }
            for index in 0..8 {
                seed_run(conn, &format!("old-{index}"), "nightly", "Success", "linear", &ago(40, index))?;
            }
            seed_run(conn, "old-parent", "nightly", "Success", "linear", &ago(45, 0))?;
            seed_run(conn, "old-child", "nightly", "Success", "subworkflow", &ago(45, 1))?;
            conn.execute(
                "UPDATE workflow_runs SET parent_run_id = 'old-parent' WHERE id = 'old-child'",
                [],
            )?;
            seed_run(conn, "old-published", "nightly", "Success", "linear", &ago(50, 0))?;
            conn.execute(
                "INSERT INTO live_page_publications (id, page_id, data_revision, workflow_id,
                     workflow_run_id, datasets_json, changed_datasets_json,
                     unchanged_datasets_json, points_added, points_removed, published_at)
                 VALUES ('publication', 'page', 1, 'nightly', 'old-published', '[\"etat\"]',
                         '[\"etat\"]', '[]', 3, 0, '2026-01-01T00:00:00Z')",
                [],
            )?;
            seed_run(conn, "old-interrupted", "nightly", "Interrupted", "linear", &ago(60, 0))?;
            for index in 0..3 {
                seed_run(conn, &format!("manual-{index}"), "manual", "Success", "linear", &ago(90, index))?;
            }
            Ok(())
        })
        .await
        .unwrap();

        let mut server = crate::core::config::default_config().server;
        server.run_payload_retention_days = 0;
        let report = run_maintenance(
            &db,
            RetentionDays::from_config(&server),
            Duration::ZERO,
            false,
        )
        .await
        .expect("no pass running")
        .unwrap();
        let trimmed: Vec<String> = (50..55)
            .map(|index| format!("recent-{index:02}"))
            .chain((0..8).map(|index| format!("old-{index}")))
            .chain(
                [
                    "old-child",
                    "old-interrupted",
                    "old-parent",
                    "old-published",
                ]
                .map(String::from),
            )
            .collect();
        assert_eq!(report.settled, 1);
        assert_eq!(report.trimmed, trimmed.len());
        let mut expected = trimmed.clone();
        expected.sort();
        assert_eq!(db.with_conn(compacted_ids).await.unwrap(), expected);
        let first = progress();
        assert!(!first.running && first.error.is_none(), "{first:?}");
        assert_eq!((first.settled, first.compacted), (1, trimmed.len() as u64));

        db.with_conn(|conn| {
            let settled = crate::db::workflows::get_run(conn, "old-interrupted")?.unwrap();
            assert_eq!(settled.status, crate::models::RunStatus::Failed);
            let child = crate::db::workflows::get_run(conn, "old-child")?.unwrap();
            assert_eq!(child.parent_run_id.as_deref(), Some("old-parent"));
            assert_eq!(child.step_results[0].output, crate::db::run_retention::REMOVED_OUTPUT);
            assert_eq!(child.step_results[0].output_bytes, Some(HEAVY as u64));
            let published: (Option<String>, i64) = conn.query_row(
                "SELECT workflow_run_id, points_added FROM live_page_publications WHERE id = 'publication'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            assert_eq!(published, (Some("old-published".to_string()), 3));
            let summaries = crate::db::workflows::get_last_run_summaries(conn)?;
            assert_eq!(summaries["nightly"].status, crate::models::RunStatus::Success);
            assert_eq!(summaries["manual"].status, crate::models::RunStatus::Success);
            let page = crate::db::workflows::list_runs_paginated(conn, "nightly", Some(100), Some(0))?;
            assert_eq!(page.len(), 67, "every run still lists");
            let manual = crate::db::workflows::get_run(conn, "manual-0")?.unwrap();
            assert_eq!(manual.step_results[0].output.len(), HEAVY, "the user's window rules manual runs");
            Ok(())
        })
        .await
        .unwrap();
        let holds = db
            .with_conn(crate::db::run_retention::retention_holds)
            .await
            .unwrap();
        assert!(
            holds
                .iter()
                .any(|hold| hold.reason == "manual_window" && hold.runs == 3),
            "{holds:?}"
        );

        // Under a GiB freed: the pass leaves the pages to SQLite, "Compact now" does not.
        let before = db.with_conn(PageState::read).await.unwrap();
        assert!(!before.incremental() && before.free_pages > 0, "{before:?}");
        run_maintenance(
            &db,
            RetentionDays::from_config(&server),
            Duration::ZERO,
            true,
        )
        .await
        .unwrap()
        .unwrap();
        let after = db.with_conn(PageState::read).await.unwrap();
        assert!(after.incremental() && after.free_pages == 0, "{after:?}");
        let freed = (trimmed.len() * 2 * HEAVY) as u64;
        assert!(
            after.file_bytes() + freed * 9 / 10 < before.file_bytes(),
            "{before:?} -> {after:?}"
        );
        assert_eq!(db_reclaim::file_sizes(db.path()), (after.file_bytes(), 0));
        assert!(progress().reclaimed_bytes > 0, "{:?}", progress());
    }

    #[tokio::test]
    async fn an_unreadable_retention_keeps_every_run() {
        let db = Database::open_in_memory().unwrap();
        runs(
            &db,
            "corrupt",
            None,
            &[("corrupt-noop", "Success", Some("no_op"), 48)],
        )
        .await;
        db.with_conn(|conn| {
            conn.execute(
                "UPDATE workflows SET retention_json = '{not json' WHERE id = 'corrupt'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
        run_pass(&db, GLOBAL, Duration::ZERO).await.unwrap();
        assert_eq!(left(&db).await, ["corrupt-noop"]);
    }
}
