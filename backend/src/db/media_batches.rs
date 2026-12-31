//! Several generations asked in one call (KT-2757): one row per call, its jobs in
//! order. What a batch owes at the end (contact sheet, notice) is read from here,
//! so a restart between the last job and the notice loses nothing.

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};

use super::media_jobs::{self, MediaJob};
use crate::models::{MediaJobStatus, MediaModality};

/// Jobs of one batch at the source at the same time. Few enough that a source
/// that breaks is not sent the whole batch, two so that it never waits for work.
pub const IN_FLIGHT: u32 = 2;

/// How a job that was never sent says so.
pub const NOT_SENT: &str = "not sent: ";
/// Why the rest of a batch was held back, after [`NOT_SENT`].
pub const SOURCE_STOPPED: &str = "the source stopped working";

#[derive(Debug, Clone, PartialEq)]
pub struct MediaBatch {
    pub id: String,
    pub discussion_id: String,
    pub message_id: String,
    pub modality: MediaModality,
    pub request_json: String,
    pub request_root_id: Option<String>,
    pub total: u32,
    pub round: u32,
    pub wake_agent_json: Option<String>,
    pub sheet_file_id: Option<String>,
    pub closed: bool,
}

pub struct NewMediaBatch<'a> {
    pub id: &'a str,
    pub discussion_id: &'a str,
    pub message_id: &'a str,
    pub modality: MediaModality,
    pub request_json: &'a str,
    pub request_root_id: Option<&'a str>,
    pub total: u32,
    pub wake_agent_json: Option<&'a str>,
}

pub fn insert(conn: &Connection, batch: NewMediaBatch<'_>, now: DateTime<Utc>) -> Result<()> {
    conn.execute(
        "INSERT INTO media_batches (id, discussion_id, message_id, modality, request_json,
             request_root_id, total, wake_agent_json, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            batch.id,
            batch.discussion_id,
            batch.message_id,
            batch.modality.as_str(),
            batch.request_json,
            batch.request_root_id,
            batch.total,
            batch.wake_agent_json,
            now.to_rfc3339(),
        ],
    )?;
    Ok(())
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<MediaBatch>> {
    let row = conn
        .query_row(
            "SELECT id, discussion_id, message_id, modality, request_json, request_root_id,
                    total, round, wake_agent_json, sheet_file_id, closed_at IS NOT NULL
             FROM media_batches WHERE id = ?1",
            [id],
            |row| {
                let modality: String = row.get(3)?;
                Ok((
                    modality,
                    MediaBatch {
                        id: row.get(0)?,
                        discussion_id: row.get(1)?,
                        message_id: row.get(2)?,
                        modality: MediaModality::Image,
                        request_json: row.get(4)?,
                        request_root_id: row.get(5)?,
                        total: row.get(6)?,
                        round: row.get(7)?,
                        wake_agent_json: row.get(8)?,
                        sheet_file_id: row.get(9)?,
                        closed: row.get(10)?,
                    },
                ))
            },
        )
        .optional()?;
    let Some((modality, batch)) = row else {
        return Ok(None);
    };
    let modality = MediaModality::parse(&modality)
        .ok_or_else(|| anyhow::anyhow!("unknown media modality: {modality}"))?;
    Ok(Some(MediaBatch { modality, ..batch }))
}

/// Ties a job to its batch; `index` starts at 1, as a person counts.
pub fn add_job(conn: &Connection, job_id: &str, batch_id: &str, index: u32) -> Result<()> {
    conn.execute(
        "UPDATE media_jobs SET batch_id = ?2, batch_index = ?3 WHERE id = ?1",
        params![job_id, batch_id, index],
    )?;
    Ok(())
}

/// The jobs of a batch, in the order they were asked.
pub fn items(conn: &Connection, id: &str) -> Result<Vec<(u32, MediaJob)>> {
    let mut stmt = conn.prepare(
        "SELECT id, batch_index FROM media_jobs WHERE batch_id = ?1 ORDER BY batch_index",
    )?;
    let ids = stmt
        .query_map([id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut items = Vec::with_capacity(ids.len());
    for (job_id, index) in ids {
        if let Some(job) = media_jobs::get(conn, &job_id)? {
            items.push((index, job));
        }
    }
    Ok(items)
}

/// Batches with nothing left to run whose end was not told yet.
pub fn finished(conn: &Connection) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM media_batches b WHERE closed_at IS NULL AND NOT EXISTS (
             SELECT 1 FROM media_jobs j
             WHERE j.batch_id = b.id AND j.status IN ('pending','running'))",
    )?;
    let ids = stmt
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

/// Records the end of a round. `false` when a resume opened the next one first.
pub fn close(conn: &Connection, id: &str, round: u32, now: DateTime<Utc>) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE media_batches SET closed_at = ?3, wake_agent_json = NULL
         WHERE id = ?1 AND round = ?2 AND closed_at IS NULL",
        params![id, round, now.to_rfc3339()],
    )? == 1)
}

pub fn set_sheet(conn: &Connection, id: &str, file_id: &str) -> Result<()> {
    conn.execute(
        "UPDATE media_batches SET sheet_file_id = ?2 WHERE id = ?1",
        params![id, file_id],
    )?;
    Ok(())
}

/// Jobs of open batches that were not sent, and the batch of each.
fn unsent(conn: &Connection, clause: &str, value: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT j.id FROM media_jobs j JOIN media_batches b ON b.id = j.batch_id
         WHERE b.closed_at IS NULL AND j.status = 'pending'
           AND j.submit_attempted_at IS NULL AND COALESCE(j.provider_job_id, '') = ''
           AND {clause} ORDER BY j.batch_index"
    ))?;
    let ids = stmt
        .query_map([value], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

fn settle_unsent(
    conn: &Connection,
    ids: &[String],
    status: MediaJobStatus,
    why: &str,
    now: DateTime<Utc>,
) -> Result<()> {
    for id in ids {
        media_jobs::fail(conn, id, status, &format!("{NOT_SENT}{why}"), now)?;
    }
    Ok(())
}

/// Stop: what an agent's batches of this room did not send yet is not sent, and
/// their notice is dropped. Returns the jobs that changed.
pub fn stop_discussion(
    conn: &Connection,
    discussion_id: &str,
    now: DateTime<Utc>,
) -> Result<Vec<String>> {
    let ids = unsent(
        conn,
        "b.request_root_id IS NOT NULL AND b.discussion_id = ?1",
        discussion_id,
    )?;
    settle_unsent(
        conn,
        &ids,
        MediaJobStatus::Cancelled,
        "the agent was stopped",
        now,
    )?;
    conn.execute(
        "UPDATE media_batches SET wake_agent_json = NULL
         WHERE discussion_id = ?1 AND wake_agent_json IS NOT NULL
           AND json_extract(wake_agent_json, '$.cli_session_id') IS NULL",
        [discussion_id],
    )?;
    Ok(ids)
}

/// Cancels what one batch did not send yet.
pub fn cancel_unsent(conn: &Connection, id: &str, now: DateTime<Utc>) -> Result<Vec<String>> {
    let ids = unsent(conn, "b.id = ?1", id)?;
    settle_unsent(
        conn,
        &ids,
        MediaJobStatus::Cancelled,
        "the batch was cancelled",
        now,
    )?;
    Ok(ids)
}

/// Holds back the rest of a local batch once its source looks broken: it stopped
/// answering, or two jobs in a row failed. One bad picture alone stops nothing.
/// `is_down` reads a job's error.
pub fn hold_back(
    conn: &Connection,
    local_connection: &str,
    is_down: impl Fn(&str) -> bool,
    now: DateTime<Utc>,
) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT b.id FROM media_batches b JOIN media_jobs j ON j.batch_id = b.id
         WHERE b.closed_at IS NULL AND j.status = 'pending' AND j.connection_id = ?1",
    )?;
    let batches = stmt
        .query_map([local_connection], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut held = Vec::new();
    for batch in batches {
        let mut stmt = conn.prepare(
            "SELECT status, COALESCE(last_error, '') FROM media_jobs
             WHERE batch_id = ?1 AND connection_id = ?2
               AND status IN ('completed','failed','timed_out')
             ORDER BY completed_at DESC, batch_index DESC LIMIT 2",
        )?;
        let last = stmt
            .query_map(params![batch, local_connection], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let failed = last
            .iter()
            .take_while(|(status, _)| status != "completed")
            .count();
        let broken = failed == 2 || (failed == 1 && is_down(&last[0].1));
        if !broken {
            continue;
        }
        let ids: Vec<String> = unsent(conn, "b.id = ?1", &batch)?
            .into_iter()
            .filter(|id| {
                matches!(media_jobs::get(conn, id), Ok(Some(job)) if job.connection_id == local_connection)
            })
            .collect();
        settle_unsent(
            conn,
            &ids,
            MediaJobStatus::Failed,
            &format!("{SOURCE_STOPPED} ({})", last[0].1),
            now,
        )?;
        held.extend(ids);
    }
    Ok(held)
}

/// A job of a batch asked again.
pub struct Again {
    pub job: String,
    pub deadline: DateTime<Utc>,
    /// Its source accepted it and never said it failed: ask what became of it.
    pub follow: bool,
}

/// Opens the next round of a batch: `jobs` go back to the queue with the prompt,
/// options and seed they had, each with its own deadline.
pub fn reopen(
    conn: &Connection,
    id: &str,
    jobs: &[Again],
    request_root_id: Option<&str>,
    wake_agent_json: Option<&str>,
    now: DateTime<Utc>,
) -> Result<bool> {
    let opened = conn.execute(
        "UPDATE media_batches SET round = round + 1, closed_at = NULL, wake_agent_json = ?2,
             request_root_id = COALESCE(?3, request_root_id)
         WHERE id = ?1 AND closed_at IS NOT NULL",
        params![id, wake_agent_json, request_root_id],
    )? == 1;
    if !opened {
        return Ok(false);
    }
    for Again {
        job,
        deadline,
        follow,
    } in jobs
    {
        conn.execute(
            // What a source accepted keeps its handle, and is followed instead of sent.
            "UPDATE media_jobs SET status = 'pending', last_error = NULL, attempts = 0,
                 submit_attempted_at = CASE WHEN ?6 THEN submit_attempted_at END,
                 provider_job_id = CASE WHEN ?6 THEN provider_job_id END,
                 source_failed = 0, started_at = NULL,
                 completed_at = NULL, scheduled_at = ?3, updated_at = ?3, deadline_at = ?4,
                 request_root_id = COALESCE(?5, request_root_id)
             WHERE id = ?1 AND batch_id = ?2 AND status IN ('failed','cancelled','timed_out')",
            params![
                job,
                id,
                now.to_rfc3339(),
                deadline.to_rfc3339(),
                request_root_id,
                follow
            ],
        )?;
    }
    Ok(true)
}
