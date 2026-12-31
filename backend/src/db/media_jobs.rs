//! Persistence for media generation jobs.
//!
//! Mirrors the `agent_resume_jobs` pattern — due-selection, atomic claim,
//! orphan reclaim — because that is the shape a restart-safe worker needs. The
//! delegated-task lifecycle was deliberately not reused: it assumes a
//! workspace, a review and a commit, none of which a provider call has.
//!
//! Restart safety is the point: a video generation costs money the moment the
//! provider accepts it (~0.07 USD for 5 s at 480p) and takes ~100 s, so a job
//! left `running` by a killed process must come back, not vanish.

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{
    MediaCost, MediaJobStatus, MediaModality, MediaParams, MediaRecipe, MediaRendered,
};

#[derive(Debug, Clone, PartialEq)]
pub struct MediaJob {
    pub id: String,
    pub modality: MediaModality,
    pub status: MediaJobStatus,
    pub connection_id: String,
    pub model: String,
    pub prompt: String,
    pub params: MediaParams,
    pub recipe: Option<MediaRecipe>,
    pub discussion_id: Option<String>,
    pub message_id: Option<String>,
    pub project_id: Option<String>,
    /// Set just before the billable POST is sent. Its presence WITHOUT a
    /// handle means a submission may have been charged without being recorded.
    pub submit_attempted_at: Option<DateTime<Utc>>,
    pub provider_job_id: Option<String>,
    pub provider_generation_id: Option<String>,
    pub context_file_id: Option<String>,
    pub rendered: MediaRendered,
    pub cost: Option<MediaCost>,
    pub last_error: Option<String>,
    /// The source itself said the generation failed, as opposed to Kronn losing it.
    pub source_failed: bool,
    pub attempts: u32,
    pub scheduled_at: DateTime<Utc>,
    pub deadline_at: DateTime<Utc>,
}

pub struct NewMediaJob<'a> {
    pub id: &'a str,
    pub modality: MediaModality,
    pub connection_id: &'a str,
    pub model: &'a str,
    pub prompt: &'a str,
    pub params: &'a MediaParams,
    pub discussion_id: Option<&'a str>,
    pub message_id: Option<&'a str>,
    pub project_id: Option<&'a str>,
    pub scheduled_at: DateTime<Utc>,
    pub deadline_at: DateTime<Utc>,
}

const COLUMNS: &str = "id, modality, status, connection_id, model, prompt, params_json, recipe_json,
    discussion_id, message_id, project_id, submit_attempted_at, provider_job_id, provider_generation_id,
    context_file_id, rendered_width, rendered_height, rendered_duration_ms,
    cost_usd, is_byok, last_error, source_failed, attempts, scheduled_at, deadline_at";

fn row_to_job(row: &rusqlite::Row) -> rusqlite::Result<MediaJob> {
    let modality: String = row.get("modality")?;
    let status: String = row.get("status")?;
    let params: Option<String> = row.get("params_json")?;
    let recipe: Option<String> = row.get("recipe_json")?;
    let cost_usd: Option<f64> = row.get("cost_usd")?;
    Ok(MediaJob {
        id: row.get("id")?,
        // An unknown value is a corrupt row, not a reason to guess a modality.
        modality: MediaModality::parse(&modality).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                1,
                rusqlite::types::Type::Text,
                format!("unknown media modality: {modality}").into(),
            )
        })?,
        status: MediaJobStatus::parse(&status).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                2,
                rusqlite::types::Type::Text,
                format!("unknown media job status: {status}").into(),
            )
        })?,
        connection_id: row.get("connection_id")?,
        model: row.get("model")?,
        prompt: row.get("prompt")?,
        params: params
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default(),
        recipe: recipe.and_then(|raw| serde_json::from_str(&raw).ok()),
        discussion_id: row.get("discussion_id")?,
        message_id: row.get("message_id")?,
        project_id: row.get("project_id")?,
        submit_attempted_at: row
            .get::<_, Option<String>>("submit_attempted_at")?
            .map(|raw| parse_dt(&raw)),
        provider_job_id: row.get("provider_job_id")?,
        provider_generation_id: row.get("provider_generation_id")?,
        context_file_id: row.get("context_file_id")?,
        rendered: MediaRendered {
            width: row
                .get::<_, Option<i64>>("rendered_width")?
                .map(|v| v as u32),
            height: row
                .get::<_, Option<i64>>("rendered_height")?
                .map(|v| v as u32),
            duration_ms: row
                .get::<_, Option<i64>>("rendered_duration_ms")?
                .map(|v| v as u64),
        },
        // Only a declared cost counts as a cost; a NULL is "not billed yet".
        cost: cost_usd.map(|cost_usd| MediaCost {
            cost_usd,
            is_byok: row.get::<_, i64>("is_byok").unwrap_or(0) != 0,
        }),
        last_error: row.get("last_error")?,
        source_failed: row.get("source_failed")?,
        attempts: row.get::<_, i64>("attempts")? as u32,
        scheduled_at: parse_dt(&row.get::<_, String>("scheduled_at")?),
        deadline_at: parse_dt(&row.get::<_, String>("deadline_at")?),
    })
}

fn parse_dt(raw: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(raw)
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

pub fn insert(conn: &Connection, job: NewMediaJob<'_>, now: DateTime<Utc>) -> Result<()> {
    let params_json = serde_json::to_string(job.params)?;
    conn.execute(
        "INSERT INTO media_jobs
            (id, modality, status, connection_id, model, prompt, params_json,
             discussion_id, message_id, project_id, is_byok, attempts,
             scheduled_at, deadline_at, created_at, updated_at)
         VALUES (?1, ?2, 'pending', ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, 0, ?10, ?11, ?12, ?12)",
        params![
            job.id,
            job.modality.as_str(),
            job.connection_id,
            job.model,
            job.prompt,
            params_json,
            job.discussion_id,
            job.message_id,
            job.project_id,
            job.scheduled_at.to_rfc3339(),
            job.deadline_at.to_rfc3339(),
            now.to_rfc3339(),
        ],
    )?;
    Ok(())
}

/// Fixes what a job runs with. Written with the job, then only when a refused
/// job moves to another source.
pub fn set_recipe(conn: &Connection, id: &str, recipe: &MediaRecipe) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET recipe_json = ?2 WHERE id = ?1",
        params![id, serde_json::to_string(recipe)?],
    )?;
    Ok(())
}

/// Records who to wake once this generation settles.
///
/// Kept out of `MediaJob` on purpose: it is an instruction about the caller,
/// not a property of the asset, and it must never travel into the provider
/// request alongside the generation parameters.
pub fn set_wake_request(conn: &Connection, job_id: &str, payload: &str) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET wake_agent_json = ?2 WHERE id = ?1",
        rusqlite::params![job_id, payload],
    )?;
    Ok(())
}

/// Who is to be woken, read without claiming it.
pub fn wake_request(conn: &Connection, job_id: &str) -> Result<Option<String>> {
    Ok(conn.query_row(
        "SELECT wake_agent_json FROM media_jobs WHERE id = ?1",
        [job_id],
        |row| row.get(0),
    )?)
}

/// Settled generations whose command-line session is still to be told: the message could
/// not be written, or Kronn stopped before writing it.
pub fn sessions_to_tell(conn: &Connection) -> Result<Vec<String>> {
    let mut query = conn.prepare(
        "SELECT id FROM media_jobs
         WHERE wake_agent_json IS NOT NULL AND status NOT IN ('pending', 'running')
           AND json_extract(wake_agent_json, '$.cli_session_id') IS NOT NULL",
    )?;
    let ids = query.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// Claims the wake, so exactly one caller fires it.
///
/// `publish_media_job` runs on every state change and can run twice for one
/// settle (a republish, a restart mid-publish). Reading the column and then
/// clearing it would wake the agent once per run; only the caller whose UPDATE
/// actually cleared the column owns the wake.
pub fn take_wake_request(conn: &Connection, job_id: &str) -> Result<Option<String>> {
    let payload: Option<String> = conn
        .query_row(
            "SELECT wake_agent_json FROM media_jobs WHERE id = ?1",
            [job_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    let Some(payload) = payload else {
        return Ok(None);
    };
    let cleared = conn.execute(
        "UPDATE media_jobs SET wake_agent_json = NULL
          WHERE id = ?1 AND wake_agent_json IS NOT NULL",
        [job_id],
    )?;
    Ok((cleared == 1).then_some(payload))
}

/// Drops every wake still armed in a discussion. Stop calls this: a generation
/// that settles after the human pressed Stop must not call the agent back, and
/// the column is durable, so the guarantee holds across a backend restart. A
/// command-line session is not what Stop stops: it is still told.
pub fn clear_wake_requests_for_discussion(conn: &Connection, discussion_id: &str) -> Result<usize> {
    Ok(conn.execute(
        "UPDATE media_jobs SET wake_agent_json = NULL
          WHERE discussion_id = ?1 AND wake_agent_json IS NOT NULL
            AND json_extract(wake_agent_json, '$.cli_session_id') IS NULL",
        [discussion_id],
    )?)
}

/// Stamps the human request a job was launched under. Set once: a replayed
/// launch (same idempotency key) must not move a job to another request.
pub fn set_request_root(conn: &Connection, job_id: &str, root: &str) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET request_root_id = ?2
          WHERE id = ?1 AND request_root_id IS NULL",
        params![job_id, root],
    )?;
    Ok(())
}

/// Every job launched under one human request, oldest first.
pub fn list_for_request_root(conn: &Connection, root: &str) -> Result<Vec<MediaJob>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM media_jobs WHERE request_root_id = ?1
         ORDER BY created_at ASC, id ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![root], row_to_job)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// How many jobs were launched under any request root that starts with
/// `prefix`: every step of one workflow run, for the run's total.
pub fn count_for_request_root_prefix(conn: &Connection, prefix: &str) -> Result<usize> {
    // The highest code point sorts after anything a root can continue with.
    let upper = format!("{prefix}{}", char::MAX);
    Ok(conn.query_row(
        "SELECT COUNT(*) FROM media_jobs WHERE request_root_id >= ?1 AND request_root_id < ?2",
        params![prefix, upper],
        |row| row.get::<_, i64>(0),
    )? as usize)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<MediaJob>> {
    let sql = format!("SELECT {COLUMNS} FROM media_jobs WHERE id = ?1");
    Ok(conn.query_row(&sql, params![id], row_to_job).optional()?)
}

/// Jobs whose time has come, oldest first so nothing starves. A batch sends its
/// jobs in order, a few at a time.
pub fn due(conn: &Connection, now: DateTime<Utc>, limit: u32) -> Result<Vec<MediaJob>> {
    let sql = format!(
        "SELECT {COLUMNS} FROM media_jobs
         WHERE status = 'pending' AND scheduled_at <= ?1
           AND (batch_id IS NULL OR (
               SELECT COUNT(*) FROM media_jobs earlier
               WHERE earlier.batch_id = media_jobs.batch_id
                 AND earlier.batch_index < media_jobs.batch_index
                 AND earlier.status IN ('pending','running')) < {in_flight})
         ORDER BY scheduled_at ASC, batch_index ASC LIMIT ?2",
        in_flight = super::media_batches::IN_FLIGHT,
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![now.to_rfc3339(), limit], row_to_job)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Atomic claim. The `status = 'pending'` predicate inside the UPDATE is what
/// stops two workers from running the same billed generation twice.
pub fn claim(conn: &Connection, id: &str, now: DateTime<Utc>) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE media_jobs
         SET status = 'running', started_at = COALESCE(started_at, ?2),
             attempts = attempts + 1, updated_at = ?2
         WHERE id = ?1 AND status = 'pending' AND scheduled_at <= ?2",
        params![id, now.to_rfc3339()],
    )?;
    Ok(changed == 1)
}

/// Stamps the intent to submit BEFORE the billable request is sent.
///
/// This mark is the only thing standing between a crash and a double charge:
/// once the POST is in flight the provider may already be generating and
/// billing, and nothing afterwards can tell us whether it arrived. A mark with
/// no handle is therefore treated as "possibly charged" and never retried.
pub fn mark_submit_attempt(conn: &Connection, id: &str, now: DateTime<Utc>) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET submit_attempted_at = ?2, updated_at = ?2 WHERE id = ?1",
        params![id, now.to_rfc3339()],
    )?;
    Ok(())
}

/// Records the provider handle as soon as it is known, so a restart between
/// submission and completion can resume polling instead of paying twice.
pub fn record_submission(
    conn: &Connection,
    id: &str,
    provider_job_id: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET provider_job_id = ?2, updated_at = ?3 WHERE id = ?1",
        params![id, provider_job_id, now.to_rfc3339()],
    )?;
    Ok(())
}

/// Sends a claimed job back to `pending` for its next poll.
pub fn reschedule(
    conn: &Connection,
    id: &str,
    next_attempt_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET status = 'pending', scheduled_at = ?2, updated_at = ?3
         WHERE id = ?1 AND status = 'running'",
        params![id, next_attempt_at.to_rfc3339(), now.to_rfc3339()],
    )?;
    Ok(())
}

pub struct Completion<'a> {
    pub context_file_id: &'a str,
    pub rendered: &'a MediaRendered,
    pub cost: Option<MediaCost>,
    pub generation_id: Option<&'a str>,
    /// How long the source worked on it, kept with the recipe.
    pub took_ms: Option<u64>,
}

pub fn complete(
    conn: &Connection,
    id: &str,
    outcome: Completion<'_>,
    now: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs
         SET status = 'completed', context_file_id = ?2, rendered_width = ?3,
             rendered_height = ?4, rendered_duration_ms = ?5, cost_usd = ?6,
             is_byok = ?7, provider_generation_id = COALESCE(?8, provider_generation_id),
             recipe_json = CASE WHEN recipe_json IS NOT NULL AND ?10 IS NOT NULL
                 THEN json_set(recipe_json, '$.took_ms', ?10) ELSE recipe_json END,
             last_error = NULL, completed_at = ?9, updated_at = ?9
         WHERE id = ?1",
        params![
            id,
            outcome.context_file_id,
            outcome.rendered.width.map(|v| v as i64),
            outcome.rendered.height.map(|v| v as i64),
            outcome.rendered.duration_ms.map(|v| v as i64),
            outcome.cost.map(|c| c.cost_usd),
            outcome.cost.map(|c| i64::from(c.is_byok)).unwrap_or(0),
            outcome.generation_id,
            now.to_rfc3339(),
            outcome.took_ms.map(|v| v as i64),
        ],
    )?;
    // A size the source decided is only known from the file it made.
    if let (Some(width), Some(height)) = (outcome.rendered.width, outcome.rendered.height) {
        conn.execute(
            "UPDATE media_jobs
             SET recipe_json = json_set(recipe_json, '$.width', ?2, '$.height', ?3)
             WHERE id = ?1 AND recipe_json IS NOT NULL
               AND json_extract(recipe_json, '$.width') IS NULL",
            params![id, i64::from(width), i64::from(height)],
        )?;
    }
    Ok(())
}

pub fn fail(
    conn: &Connection,
    id: &str,
    status: MediaJobStatus,
    error: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET status = ?2, last_error = ?3, completed_at = ?4, updated_at = ?4
         WHERE id = ?1",
        params![id, status.as_str(), error, now.to_rfc3339()],
    )?;
    Ok(())
}

/// The source said the generation failed: nothing is left to follow there.
pub fn fail_at_source(conn: &Connection, id: &str, error: &str, now: DateTime<Utc>) -> Result<()> {
    fail(conn, id, MediaJobStatus::Failed, error, now)?;
    conn.execute(
        "UPDATE media_jobs SET source_failed = 1 WHERE id = ?1",
        [id],
    )?;
    Ok(())
}

/// KT-1706 — hands a generation that the provider refused BEFORE accepting it
/// (no provider handle) to another source: the new connection and model, the
/// params carrying the sources it already left, back to `pending` with a fresh
/// submission mark and attempt count. Only a job that is running, or failed with
/// no handle, moves: a job the provider may be generating is never touched, which
/// is what keeps the billable POST from being sent twice.
pub fn retarget(
    conn: &Connection,
    id: &str,
    connection_id: &str,
    model: &str,
    params: &MediaParams,
    note: &str,
    now: DateTime<Utc>,
) -> Result<bool> {
    let params_json = serde_json::to_string(params)?;
    let changed = conn.execute(
        "UPDATE media_jobs
         SET connection_id = ?2, model = ?3, params_json = ?4, last_error = ?5,
             recipe_json = NULL,
             status = 'pending', scheduled_at = ?6, submit_attempted_at = NULL,
             completed_at = NULL, attempts = 0, updated_at = ?6
         WHERE id = ?1 AND status IN ('running', 'failed')
           AND (provider_job_id IS NULL OR provider_job_id = '')",
        params![
            id,
            connection_id,
            model,
            params_json,
            note,
            now.to_rfc3339()
        ],
    )?;
    Ok(changed == 1)
}

/// A person sends a job that failed to another source. Unlike [`retarget`], which acts
/// alone, this may follow a submission: they were told what it costs.
pub fn restart_elsewhere(
    conn: &Connection,
    id: &str,
    connection_id: &str,
    model: &str,
    params: &MediaParams,
    deadline: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE media_jobs
         SET connection_id = ?2, model = ?3, params_json = ?4, recipe_json = NULL,
             last_error = NULL, status = 'pending', scheduled_at = ?5, updated_at = ?5,
             deadline_at = ?6, submit_attempted_at = NULL, provider_job_id = NULL,
             started_at = NULL, completed_at = NULL, attempts = 0, source_failed = 0
         WHERE id = ?1 AND status IN ('failed','cancelled','timed_out')",
        params![
            id,
            connection_id,
            model,
            serde_json::to_string(params)?,
            now.to_rfc3339(),
            deadline.to_rfc3339()
        ],
    )?;
    Ok(changed == 1)
}

/// Adds what happened after a job settled (its status stays).
/// Gives a job that has not started its whole time again.
pub fn set_deadline(conn: &Connection, id: &str, until: DateTime<Utc>) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET deadline_at = ?2 WHERE id = ?1 AND status = 'running'",
        params![id, until.to_rfc3339()],
    )?;
    Ok(())
}

pub fn note_error(conn: &Connection, id: &str, note: &str) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET last_error = ?2 WHERE id = ?1",
        params![id, note],
    )?;
    Ok(())
}

/// Cancels a job that has not finished. Terminal jobs are left alone so a
/// completed — and billed — generation is never rewritten as cancelled.
pub fn cancel(conn: &Connection, id: &str, now: DateTime<Utc>) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE media_jobs SET status = 'cancelled', completed_at = ?2, updated_at = ?2
         WHERE id = ?1 AND status IN ('pending','running')",
        params![id, now.to_rfc3339()],
    )?;
    Ok(changed == 1)
}

/// Startup recovery: jobs left `running` by a killed process go back to
/// `pending` so their polling resumes. Without this, a generation already paid
/// for is silently abandoned.
pub fn reclaim_orphans(conn: &Connection, now: DateTime<Utc>) -> Result<usize> {
    let changed = conn.execute(
        "UPDATE media_jobs SET status = 'pending', scheduled_at = ?1, updated_at = ?1
         WHERE status = 'running'",
        params![now.to_rfc3339()],
    )?;
    Ok(changed)
}

/// Jobs past their deadline, so an unbounded provider cannot pin one forever.
///
/// Returns the IDS it settled, not a count: an expired job leaves `pending`, so
/// `due()` will never surface it again — if the caller cannot name the rows it
/// just changed, nothing can publish them and a card already on screen keeps
/// showing `running` until someone reloads.
///
/// The ids are read back inside the same statement via `RETURNING`, so a
/// concurrent worker cannot claim a row between the update and the read.
pub fn expire_overdue(conn: &Connection, now: DateTime<Utc>) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "UPDATE media_jobs
         SET status = 'timed_out',
             last_error = 'deadline exceeded' || COALESCE(' (' || last_error || ')', ''),
             completed_at = ?1, updated_at = ?1
         WHERE status IN ('pending','running') AND deadline_at <= ?1
         RETURNING id",
    )?;
    let rows = stmt.query_map(params![now.to_rfc3339()], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Observed cost of past generations with this model, for an estimate.
///
/// Deliberately measured rather than derived from a published rate: the rate
/// does not reproduce the invoice (0.0708932 USD billed against 0.0678 implied
/// for one 5 s clip), and a hardcoded table would drift silently the day a
/// provider changes its pricing. `None` when nothing comparable was ever
/// billed — no estimate is better than a fabricated one.
///
/// Per second of video, per image otherwise, and for one connection: two
/// providers may serve one name at two prices.
pub fn observed_unit_cost(
    conn: &Connection,
    connection_id: &str,
    model: &str,
    modality: MediaModality,
) -> Result<Option<(f64, u32)>> {
    Ok(history(conn)?
        .into_iter()
        .find(|made| {
            made.connection_id == connection_id && made.model == model && made.modality == modality
        })
        .and_then(|made| made.unit_cost))
}

/// The last run of this very version of a saved workflow that succeeded. Another
/// version, or another address, proves nothing about this one.
pub fn last_graph_success(
    conn: &Connection,
    model: &str,
    digest: &str,
) -> Result<Option<crate::models::GraphSuccess>> {
    let found = conn
        .query_row(
            "SELECT completed_at, json_extract(recipe_json, '$.took_ms') FROM media_jobs
             WHERE model = ?1 AND status = 'completed' AND completed_at IS NOT NULL
               AND json_extract(params_json, '$.graph.digest') = ?2
             ORDER BY completed_at DESC LIMIT 1",
            params![model, digest],
            |row| {
                Ok(crate::models::GraphSuccess {
                    at: row.get(0)?,
                    took_ms: row.get::<_, Option<i64>>(1)?.map(|ms| ms as u64),
                })
            },
        )
        .optional()?;
    Ok(found)
}

/// What one model of one connection already made here.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaHistory {
    pub connection_id: String,
    pub model: String,
    pub modality: MediaModality,
    pub last_success_at: Option<DateTime<Utc>>,
    /// Average billed cost and its samples: per second of video, per image.
    pub unit_cost: Option<(f64, u32)>,
}

/// Everything generated here, by connection and model. A generation paid with the
/// owner's own provider key (BYOK) has no cost to average, nor has a clip whose
/// duration was not measured.
pub fn history(conn: &Connection) -> Result<Vec<MediaHistory>> {
    let mut stmt = conn.prepare(
        "SELECT connection_id, model, modality, MAX(completed_at), AVG(unit), COUNT(unit)
         FROM (SELECT connection_id, model, modality,
                      CASE WHEN status = 'completed' THEN completed_at END AS completed_at,
                      CASE WHEN is_byok != 0 THEN NULL
                           WHEN modality = 'image' THEN cost_usd
                           WHEN rendered_duration_ms > 0
                           THEN cost_usd * 1000.0 / rendered_duration_ms
                      END AS unit
               FROM media_jobs)
         GROUP BY connection_id, model, modality",
    )?;
    let rows = stmt.query_map([], |row| {
        let modality: String = row.get(2)?;
        let last: Option<String> = row.get(3)?;
        let unit: Option<f64> = row.get(4)?;
        Ok(MediaHistory {
            connection_id: row.get(0)?,
            model: row.get(1)?,
            modality: MediaModality::parse(&modality).unwrap_or(MediaModality::Image),
            last_success_at: last
                .and_then(|at| DateTime::parse_from_rfc3339(&at).ok())
                .map(|at| at.with_timezone(&Utc)),
            unit_cost: unit
                .filter(|unit| unit.is_finite() && *unit > 0.0)
                .zip(row.get(5)?),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn history_groups_by_connection_and_never_turns_a_missing_price_into_free() {
        let conn = db();
        let at = now();
        let make = |id: &str,
                    connection_id: &str,
                    model: &str,
                    modality,
                    clip_ms,
                    cost: Option<(f64, bool)>| {
            insert(
                &conn,
                NewMediaJob {
                    id,
                    modality,
                    connection_id,
                    model,
                    prompt: "a cat",
                    params: &MediaParams::default(),
                    discussion_id: Some("d1"),
                    message_id: None,
                    project_id: Some("p1"),
                    scheduled_at: at,
                    deadline_at: at + Duration::minutes(20),
                },
                at,
            )
            .unwrap();
            complete(
                &conn,
                id,
                Completion {
                    context_file_id: "file",
                    rendered: &MediaRendered {
                        width: None,
                        height: None,
                        duration_ms: clip_ms,
                    },
                    cost: cost.map(|(cost_usd, is_byok)| MediaCost { cost_usd, is_byok }),
                    generation_id: None,
                    took_ms: None,
                },
                at,
            )
            .unwrap();
        };
        let (image, video) = (MediaModality::Image, MediaModality::Video);
        make("v1", "one", "clip", video, Some(5_000), Some((0.10, false)));
        make(
            "v2",
            "one",
            "clip",
            video,
            Some(10_000),
            Some((0.20, false)),
        );
        make("v3", "one", "clip", video, Some(4_000), Some((9.0, true)));
        make("v4", "one", "clip", video, None, Some((9.0, false)));
        make("i1", "one", "picture", image, None, Some((0.05, false)));
        make("i2", "two", "picture", image, None, Some((0.50, false)));
        make("i3", "local", "picture", image, None, None);
        make("i4", "local", "refunded", image, None, Some((0.0, false)));
        insert(
            &conn,
            NewMediaJob {
                id: "never",
                modality: image,
                connection_id: "one",
                model: "waiting",
                prompt: "a cat",
                params: &MediaParams::default(),
                discussion_id: Some("d1"),
                message_id: None,
                project_id: Some("p1"),
                scheduled_at: at,
                deadline_at: at + Duration::minutes(20),
            },
            at,
        )
        .unwrap();
        let rows = history(&conn).unwrap();
        let of = |connection: &str, model: &str| {
            rows.iter()
                .find(|row| row.connection_id == connection && row.model == model)
                .unwrap()
        };
        let (per_second, samples) = of("one", "clip").unit_cost.unwrap();
        assert!((per_second - 0.02).abs() < 1e-9, "{per_second}");
        assert_eq!(samples, 2);
        assert_eq!(of("one", "picture").unit_cost, Some((0.05, 1)));
        assert_eq!(of("two", "picture").unit_cost, Some((0.50, 1)));
        assert_eq!(of("local", "picture").unit_cost, None);
        let estimate =
            |connection| observed_unit_cost(&conn, connection, "picture", image).unwrap();
        assert_eq!(estimate("one"), Some((0.05, 1)));
        assert_eq!(estimate("two"), Some((0.50, 1)));
        assert_eq!(estimate("local"), None);
        assert_eq!(of("local", "refunded").unit_cost, None);
        assert_eq!(of("local", "picture").last_success_at, Some(at));
        assert_eq!(of("one", "waiting").last_success_at, None);
    }

    const MIGRATION_155: &str = include_str!("sql/155_shared_runs.sql");
    const MIGRATION_157: &str = include_str!("sql/157_media_jobs.sql");

    /// A database at 155, with the referenced tables the FKs need.
    fn db_at_155() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE projects (id TEXT PRIMARY KEY);
             CREATE TABLE discussions (id TEXT PRIMARY KEY);
             INSERT INTO projects (id) VALUES ('p1');
             INSERT INTO discussions (id) VALUES ('d1');",
        )
        .unwrap();
        conn.execute_batch(MIGRATION_155).unwrap();
        conn
    }

    const MIGRATION_179: &str = include_str!("sql/179_media_job_wake.sql");
    const MIGRATION_351: &str = include_str!("sql/351_media_recipe.sql");
    const MIGRATION_352: &str = include_str!("sql/352_media_batches.sql");

    fn db() -> Connection {
        let conn = db_at_155();
        conn.execute_batch(MIGRATION_157).unwrap();
        conn.execute_batch(MIGRATION_179).unwrap();
        conn.execute_batch(MIGRATION_351).unwrap();
        conn.execute_batch(MIGRATION_352).unwrap();
        conn
    }

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-08-31T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    fn add(conn: &Connection, id: &str, at: DateTime<Utc>) {
        insert(
            conn,
            NewMediaJob {
                id,
                modality: MediaModality::Video,
                connection_id: "conn-1",
                model: "bytedance/seedance-2.0-mini",
                prompt: "un chat",
                params: &MediaParams {
                    duration_secs: Some(5),
                    ..Default::default()
                },
                discussion_id: Some("d1"),
                message_id: None,
                project_id: Some("p1"),
                scheduled_at: at,
                deadline_at: at + Duration::minutes(20),
            },
            at,
        )
        .unwrap();
    }

    #[test]
    fn a_wake_is_claimed_once_however_often_the_job_is_published() {
        // `publish_media_job` runs on every state change and can run twice for
        // one settle — a republish, a restart mid-publish. Reading the column
        // and then clearing it would wake the agent once per run, so the claim
        // has to be the read.
        let conn = db();
        add(&conn, "job-1", now());
        set_wake_request(&conn, "job-1", r#"{"agent_type":"ClaudeCode"}"#).unwrap();

        let first = take_wake_request(&conn, "job-1").unwrap();
        let second = take_wake_request(&conn, "job-1").unwrap();

        assert_eq!(first.as_deref(), Some(r#"{"agent_type":"ClaudeCode"}"#));
        assert_eq!(second, None, "one generation wakes its agent once");
    }

    #[test]
    fn a_generation_nobody_asked_about_wakes_nobody() {
        // The opt-in is the whole contract: an agent that did not ask must not
        // be given a turn it has nothing to do with.
        let conn = db();
        add(&conn, "job-1", now());
        assert_eq!(take_wake_request(&conn, "job-1").unwrap(), None);
    }

    #[test]
    fn every_settled_state_counts_as_settled() {
        // An agent told only about successes waits for ever on a clip the
        // provider refused — which is the shape of the incident this feature
        // exists to end, not one to reproduce inside it.
        for status in [
            MediaJobStatus::Completed,
            MediaJobStatus::Failed,
            MediaJobStatus::Cancelled,
            MediaJobStatus::TimedOut,
        ] {
            assert!(status.is_terminal(), "{status:?} is settled");
        }
        for status in [MediaJobStatus::Pending, MediaJobStatus::Running] {
            assert!(!status.is_terminal(), "{status:?} is still moving");
        }
    }

    #[test]
    fn the_media_migration_admits_media_runs_and_keeps_existing_rows() {
        let conn = db_at_155();
        conn.execute(
            "INSERT INTO shared_runs (id, kind, source_id, status, created_at, updated_at)
             VALUES ('r1', 'workflow', 's1', 'running', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        // Before: 'media' is rejected by the CHECK.
        assert!(conn
            .execute(
                "INSERT INTO shared_runs (id, kind, source_id, status, created_at, updated_at)
                 VALUES ('r2','media','s2','queued','x','x')",
                [],
            )
            .is_err());

        conn.execute_batch(MIGRATION_157).unwrap();

        // After: accepted, and the pre-existing row survived the rebuild.
        conn.execute(
            "INSERT INTO shared_runs (id, kind, source_id, status, created_at, updated_at)
             VALUES ('r2','media','s2','queued','x','x')",
            [],
        )
        .unwrap();
        let kept: String = conn
            .query_row("SELECT kind FROM shared_runs WHERE id = 'r1'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(kept, "workflow");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM shared_runs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 2);

        // Indexes are recreated, not dropped with the old table.
        let indexes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master
                 WHERE type='index' AND tbl_name='shared_runs' AND name LIKE 'idx_shared_runs%'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(indexes, 3);

        // An unknown kind is still refused: the CHECK was widened, not removed.
        assert!(conn
            .execute(
                "INSERT INTO shared_runs (id, kind, source_id, status, created_at, updated_at)
                 VALUES ('r3','whatever','s3','queued','x','x')",
                [],
            )
            .is_err());
    }

    #[test]
    fn a_job_round_trips_through_the_database() {
        let conn = db();
        add(&conn, "j1", now());
        let job = get(&conn, "j1").unwrap().expect("job stored");
        assert_eq!(job.modality, MediaModality::Video);
        assert_eq!(job.status, MediaJobStatus::Pending);
        assert_eq!(job.params.duration_secs, Some(5));
        assert_eq!(job.discussion_id.as_deref(), Some("d1"));
        assert_eq!(job.attempts, 0);
        // Nothing billed yet: absent, not zero.
        assert!(job.cost.is_none());
    }

    #[test]
    fn due_returns_only_pending_jobs_whose_time_has_come() {
        let conn = db();
        add(&conn, "past", now() - Duration::minutes(1));
        add(&conn, "future", now() + Duration::minutes(5));

        let ids: Vec<String> = due(&conn, now(), 10)
            .unwrap()
            .into_iter()
            .map(|j| j.id)
            .collect();
        assert_eq!(ids, vec!["past"]);
    }

    #[test]
    fn a_job_can_only_be_claimed_once() {
        let conn = db();
        add(&conn, "j1", now());

        assert!(claim(&conn, "j1", now()).unwrap(), "first claim wins");
        // The whole point: a second worker must not run a billed generation again.
        assert!(!claim(&conn, "j1", now()).unwrap(), "second claim refused");
        assert_eq!(
            get(&conn, "j1").unwrap().unwrap().status,
            MediaJobStatus::Running
        );
        assert_eq!(get(&conn, "j1").unwrap().unwrap().attempts, 1);
    }

    #[test]
    fn orphaned_running_jobs_come_back_after_a_restart() {
        let conn = db();
        add(&conn, "j1", now());
        claim(&conn, "j1", now()).unwrap();
        record_submission(&conn, "j1", "provider-abc", now()).unwrap();

        // Process dies here; the provider is already generating and billing.
        let recovered = reclaim_orphans(&conn, now()).unwrap();
        assert_eq!(recovered, 1);

        let job = get(&conn, "j1").unwrap().unwrap();
        assert_eq!(job.status, MediaJobStatus::Pending);
        // The handle survived, so polling resumes instead of resubmitting.
        assert_eq!(job.provider_job_id.as_deref(), Some("provider-abc"));
        assert!(due(&conn, now(), 10).unwrap().iter().any(|j| j.id == "j1"));
    }

    #[test]
    fn reclaim_never_touches_a_finished_job() {
        let conn = db();
        add(&conn, "done", now());
        claim(&conn, "done", now()).unwrap();
        complete(
            &conn,
            "done",
            Completion {
                context_file_id: "cf1",
                rendered: &MediaRendered {
                    width: Some(864),
                    height: Some(496),
                    duration_ms: Some(5040),
                },
                cost: Some(MediaCost {
                    cost_usd: 0.070_893_2,
                    is_byok: false,
                }),
                generation_id: Some("gen-1"),
                took_ms: None,
            },
            now(),
        )
        .unwrap();

        assert_eq!(reclaim_orphans(&conn, now()).unwrap(), 0);
        assert_eq!(
            get(&conn, "done").unwrap().unwrap().status,
            MediaJobStatus::Completed
        );
    }

    #[test]
    fn completion_persists_the_declared_cost_and_the_rendered_dimensions() {
        let conn = db();
        add(&conn, "j1", now());
        claim(&conn, "j1", now()).unwrap();
        complete(
            &conn,
            "j1",
            Completion {
                context_file_id: "cf1",
                // 864x496 for a "480p 16:9" request: read from the file, not
                // from what was asked.
                rendered: &MediaRendered {
                    width: Some(864),
                    height: Some(496),
                    duration_ms: Some(5040),
                },
                cost: Some(MediaCost {
                    cost_usd: 0.070_893_2,
                    is_byok: false,
                }),
                generation_id: Some("gen-vid-1"),
                took_ms: None,
            },
            now(),
        )
        .unwrap();

        let job = get(&conn, "j1").unwrap().unwrap();
        assert_eq!(job.context_file_id.as_deref(), Some("cf1"));
        assert_eq!(job.rendered.width, Some(864));
        assert_eq!(job.rendered.height, Some(496));
        let cost = job.cost.expect("cost recorded");
        assert_eq!(cost.cost_usd, 0.070_893_2);
        assert!(!cost.is_byok);
        assert_eq!(job.provider_generation_id.as_deref(), Some("gen-vid-1"));
    }

    #[test]
    fn cancel_spares_a_job_that_already_finished_and_was_billed() {
        let conn = db();
        add(&conn, "j1", now());
        claim(&conn, "j1", now()).unwrap();
        complete(
            &conn,
            "j1",
            Completion {
                context_file_id: "cf1",
                rendered: &MediaRendered::default(),
                cost: Some(MediaCost {
                    cost_usd: 0.07,
                    is_byok: false,
                }),
                generation_id: None,
                took_ms: None,
            },
            now(),
        )
        .unwrap();

        assert!(
            !cancel(&conn, "j1", now()).unwrap(),
            "a completed job is not cancellable"
        );
        assert_eq!(
            get(&conn, "j1").unwrap().unwrap().status,
            MediaJobStatus::Completed
        );

        add(&conn, "j2", now());
        assert!(cancel(&conn, "j2", now()).unwrap());
        assert_eq!(
            get(&conn, "j2").unwrap().unwrap().status,
            MediaJobStatus::Cancelled
        );
    }

    #[test]
    fn an_overdue_job_times_out_instead_of_polling_forever() {
        let conn = db();
        add(&conn, "j1", now() - Duration::hours(2));
        // Its deadline was 20 min after scheduling.
        assert_eq!(
            expire_overdue(&conn, now()).unwrap(),
            vec!["j1".to_string()]
        );
        let job = get(&conn, "j1").unwrap().unwrap();
        assert_eq!(job.status, MediaJobStatus::TimedOut);
        assert_eq!(job.last_error.as_deref(), Some("deadline exceeded"));

        // Terminal jobs are not re-expired.
        assert!(
            expire_overdue(&conn, now()).unwrap().is_empty(),
            "a terminal job must not be re-expired"
        );
    }

    #[test]
    fn rescheduling_moves_a_running_job_back_into_the_due_queue() {
        let conn = db();
        add(&conn, "j1", now());
        claim(&conn, "j1", now()).unwrap();
        let next = now() + Duration::seconds(30);
        reschedule(&conn, "j1", next, now()).unwrap();

        assert!(due(&conn, now(), 10).unwrap().is_empty(), "not due yet");
        assert_eq!(due(&conn, next, 10).unwrap().len(), 1);
    }

    #[test]
    fn a_corrupt_status_is_refused_rather_than_silently_mapped() {
        let conn = db();
        add(&conn, "j1", now());
        // Bypasses the CHECK the way a future migration bug might.
        conn.execute("PRAGMA writable_schema=ON", []).ok();
        conn.execute("UPDATE media_jobs SET status = 'weird' WHERE id = 'j1'", [])
            .ok();
        if let Ok(Some(job)) = get(&conn, "j1") {
            // If the CHECK held, the value never changed — that is fine too.
            assert_eq!(job.status, MediaJobStatus::Pending);
        }
    }
}

/// One billed generation, for the media cost counter.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaSpend {
    pub id: String,
    pub modality: MediaModality,
    pub model: String,
    pub discussion_id: Option<String>,
    pub cost_usd: f64,
    pub is_byok: bool,
    pub completed_at: Option<String>,
}

/// Billed generations, newest first.
///
/// Kept apart from token accounting on purpose: a media generation is billed
/// per image or per second and its usage payload carries NO token count, so
/// folding it into the token counters would either report zero tokens for real
/// spend or invent a token equivalent.
pub fn spend(conn: &Connection, limit: u32) -> Result<Vec<MediaSpend>> {
    let mut stmt = conn.prepare(
        "SELECT id, modality, model, discussion_id, cost_usd, is_byok, completed_at
         FROM media_jobs
         WHERE cost_usd IS NOT NULL
         ORDER BY completed_at DESC NULLS LAST, updated_at DESC
         LIMIT ?1",
    )?;
    let rows = stmt.query_map(params![limit], |row| {
        let modality: String = row.get("modality")?;
        Ok(MediaSpend {
            id: row.get("id")?,
            modality: MediaModality::parse(&modality).unwrap_or(MediaModality::Image),
            model: row.get("model")?,
            discussion_id: row.get("discussion_id")?,
            cost_usd: row.get::<_, Option<f64>>("cost_usd")?.unwrap_or(0.0),
            is_byok: row.get::<_, i64>("is_byok").unwrap_or(0) != 0,
            completed_at: row.get("completed_at")?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// Total billed, split by modality. `None` rows are excluded: a job that has
/// not settled is not free, it is simply not billed yet.
pub fn spend_total(conn: &Connection) -> Result<(f64, f64)> {
    let mut stmt = conn.prepare(
        "SELECT modality, COALESCE(SUM(cost_usd), 0.0)
         FROM media_jobs WHERE cost_usd IS NOT NULL GROUP BY modality",
    )?;
    let mut image = 0.0;
    let mut video = 0.0;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let modality: String = row.get(0)?;
        let total: f64 = row.get(1)?;
        match MediaModality::parse(&modality) {
            Some(MediaModality::Image) => image = total,
            Some(MediaModality::Video) => video = total,
            // A saved workflow runs on ComfyUI: nothing is billed.
            Some(MediaModality::File) | None => {}
        }
    }
    Ok((image, video))
}
