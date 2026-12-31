//! ComfyUI workflows a person brings, and the files their runs made (KT-2729).

use anyhow::Result;
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};

use crate::models::{ExportedGraph, MediaJobOutput, MediaModality, SavedGraph};

#[derive(Debug, Clone, PartialEq)]
pub struct StoredGraph {
    pub id: String,
    pub project_id: Option<String>,
    pub discussion_id: Option<String>,
    pub creator: String,
    pub draft: Option<SavedGraph>,
    pub draft_by: Option<String>,
    pub approved: Option<SavedGraph>,
    pub approved_digest: Option<String>,
    pub approved_at: Option<String>,
    pub updated_at: String,
}

/// Where a draft comes from.
#[derive(Debug, Clone, Default)]
pub struct Origin {
    pub project_id: Option<String>,
    pub discussion_id: Option<String>,
    pub by: String,
}

fn row_to_graph(row: &rusqlite::Row) -> rusqlite::Result<StoredGraph> {
    let version = |column: &str| -> rusqlite::Result<Option<SavedGraph>> {
        let raw: Option<String> = row.get(column)?;
        raw.map(|raw| {
            serde_json::from_str(&raw).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    error.into(),
                )
            })
        })
        .transpose()
    };
    Ok(StoredGraph {
        id: row.get("id")?,
        project_id: row.get("project_id")?,
        discussion_id: row.get("discussion_id")?,
        creator: row.get("creator")?,
        draft: version("draft_json")?,
        draft_by: row.get("draft_by")?,
        approved: version("approved_json")?,
        approved_digest: row.get("approved_digest")?,
        approved_at: row.get("approved_at")?,
        updated_at: row.get("updated_at")?,
    })
}

pub fn list(conn: &Connection) -> Result<Vec<StoredGraph>> {
    let mut query = conn.prepare("SELECT * FROM media_workflows ORDER BY id")?;
    let rows = query.query_map([], row_to_graph)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<StoredGraph>> {
    Ok(conn
        .query_row(
            "SELECT * FROM media_workflows WHERE id = ?1",
            [id],
            row_to_graph,
        )
        .optional()?)
}

/// A new workflow, or a draft beside the version that runs.
pub fn save_draft(
    conn: &Connection,
    id: &str,
    version: &SavedGraph,
    origin: &Origin,
    now: DateTime<Utc>,
) -> Result<()> {
    conn.execute(
        "INSERT INTO media_workflows(id, project_id, discussion_id, creator, draft_json,
             draft_by, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?4, ?6, ?6)
         ON CONFLICT(id) DO UPDATE SET project_id = ?2, discussion_id = ?3,
             draft_json = ?5, draft_by = ?4, updated_at = ?6",
        params![
            id,
            origin.project_id,
            origin.discussion_id,
            origin.by,
            serde_json::to_string(version)?,
            now.to_rfc3339(),
        ],
    )?;
    Ok(())
}

/// Every one, with both versions when a change waits beside the one that runs.
pub fn exported(conn: &Connection) -> Result<Vec<ExportedGraph>> {
    let one = |stored: StoredGraph| {
        let (version, change) = match (stored.approved, stored.draft) {
            (Some(approved), draft) => (approved, draft),
            (None, draft) => (draft?, None),
        };
        Some(ExportedGraph {
            id: stored.id,
            version,
            change,
        })
    };
    Ok(list(conn)?.into_iter().filter_map(one).collect())
}

/// Each comes back as a draft: an archive approves nothing. One already here stays. A
/// change that waited comes back beside its workflow, under an id of its own.
pub fn import(conn: &Connection, archived: &[ExportedGraph], now: DateTime<Utc>) -> Result<()> {
    let origin = Origin {
        by: "import".into(),
        ..Origin::default()
    };
    let mut changes = Vec::new();
    for archive in archived {
        if get(conn, &archive.id)?.is_none() {
            save_draft(conn, &archive.id, &archive.version, &origin, now)?;
            changes.extend(archive.change.iter().map(|change| (&archive.id, change)));
        }
    }
    // Last, so that no change takes the id of a workflow of the archive.
    for (id, change) in changes {
        let mut own = format!("{id}-draft");
        let mut number = 2;
        while get(conn, &own)?.is_some() {
            own = format!("{id}-draft-{number}");
            number += 1;
        }
        save_draft(conn, &own, change, &origin, now)?;
    }
    Ok(())
}

/// Makes `version` the one that runs. `false`: the draft a person read is no longer there.
pub fn approve(
    conn: &Connection,
    id: &str,
    version: &SavedGraph,
    digest: &str,
    now: DateTime<Utc>,
) -> Result<bool> {
    let json = serde_json::to_string(version)?;
    let changed = conn.execute(
        "UPDATE media_workflows
         SET approved_json = ?2, approved_digest = ?3, approved_at = ?4, updated_at = ?4,
             draft_json = NULL, draft_by = NULL
         WHERE id = ?1 AND COALESCE(draft_json, approved_json) = ?2",
        params![id, json, digest, now.to_rfc3339()],
    )?;
    Ok(changed == 1)
}

/// A new name or note on the version that runs, which stays the one approved.
pub fn describe(conn: &Connection, id: &str, version: &SavedGraph, digest: &str) -> Result<bool> {
    let changed = conn.execute(
        "UPDATE media_workflows SET approved_json = ?2, draft_json = NULL, draft_by = NULL
         WHERE id = ?1 AND approved_digest = ?3",
        params![id, serde_json::to_string(version)?, digest],
    )?;
    Ok(changed == 1)
}

/// Drops the draft and keeps the approved version; without one, the workflow goes too.
pub fn drop_draft(conn: &Connection, id: &str) -> Result<bool> {
    let kept = conn.execute(
        "UPDATE media_workflows SET draft_json = NULL, draft_by = NULL
         WHERE id = ?1 AND draft_json IS NOT NULL AND approved_json IS NOT NULL",
        [id],
    )?;
    if kept == 1 {
        return Ok(true);
    }
    let gone = conn.execute(
        "DELETE FROM media_workflows WHERE id = ?1 AND approved_json IS NULL",
        [id],
    )?;
    Ok(gone == 1)
}

pub fn delete(conn: &Connection, id: &str) -> Result<bool> {
    Ok(conn.execute("DELETE FROM media_workflows WHERE id = ?1", [id])? == 1)
}

pub fn add_output(
    conn: &Connection,
    job_id: &str,
    position: usize,
    output: &MediaJobOutput,
) -> Result<()> {
    conn.execute(
        "INSERT INTO media_job_outputs(job_id, position, name, kind, context_file_id)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            job_id,
            position as i64,
            output.name,
            output.kind.as_str(),
            output.context_file_id,
        ],
    )?;
    Ok(())
}

/// The files a job made so far, in the declared order. Empty for a job with one result.
pub fn outputs(conn: &Connection, job_id: &str) -> Result<Vec<MediaJobOutput>> {
    let mut query = conn.prepare(
        "SELECT name, kind, context_file_id FROM media_job_outputs
         WHERE job_id = ?1 ORDER BY position",
    )?;
    let rows = query.query_map([job_id], |row| {
        let kind: String = row.get(1)?;
        Ok(MediaJobOutput {
            name: row.get(0)?,
            kind: MediaModality::parse(&kind).unwrap_or(MediaModality::File),
            context_file_id: row.get(2)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "media_workflows_test.rs"]
mod media_workflows_test;
