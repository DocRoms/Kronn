//! The history of a workflow's definition (KT-2522). `db::workflows` records a revision in
//! every write, in the write's own savepoint; what only this Kronn decides (turned on,
//! pinned, project, retention, approvals, shadows) is no part of it.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

use super::parse_dt;
use crate::core::workflow_folder::{pack, unpack, Files};
use crate::models::{
    ArchivedWorkflowRevision, Workflow, WorkflowAuthor, WorkflowAuthorKind, WorkflowHistory,
    WorkflowProjectScope, WorkflowRevisionSummary,
};

const LOCAL: [&str; 8] = [
    "id",
    "project_id",
    "project_scope",
    "enabled",
    "pinned",
    "retention",
    "created_at",
    "updated_at",
];
/// An approval read back from history would approve what a person withdrew since.
/// Which lines an agent wrote is kept: putting them back must not make them a person's.
const LOCAL_STEP: [&str; 4] = [
    "shadows",
    "shadow_merge",
    "exec_unmodelled_args_approved",
    "exec_approved_by_trust",
];

/// What a revision keeps of `workflow`.
pub fn definition(workflow: &Workflow) -> Result<Value> {
    let mut definition = serde_json::to_value(workflow)?;
    let fields = definition
        .as_object_mut()
        .context("a workflow is an object")?;
    for name in LOCAL {
        fields.remove(name);
    }
    for steps in ["steps", "on_failure"] {
        let steps = fields.get_mut(steps).and_then(Value::as_array_mut);
        for step in steps.into_iter().flatten() {
            if let Some(step) = step.as_object_mut() {
                for name in LOCAL_STEP {
                    step.remove(name);
                }
            }
        }
    }
    Ok(definition)
}

fn sha256(text: &str) -> String {
    crate::core::repository_resources::sha256(text.as_bytes())
}

/// Objects keep their keys sorted (serde_json without `preserve_order`), so equal
/// definitions share it, whatever version of the folder writes them.
fn digest(definition: &Value) -> Result<String> {
    Ok(sha256(&serde_json::to_string(definition)?))
}

/// Where `workflow` lives: its project, and the other projects it serves.
fn place(workflow: &Workflow) -> Result<String> {
    Ok(serde_json::to_string(&(
        &workflow.project_id,
        &workflow.project_scope,
    ))?)
}

/// Runs `work`, or leaves no trace of it. A savepoint: the caller may already be in a
/// transaction, and may go on after an error.
fn whole<T>(conn: &Connection, work: impl FnOnce() -> Result<T>) -> Result<T> {
    conn.execute_batch("SAVEPOINT workflow_revision")?;
    let done = work();
    if done.is_err() {
        conn.execute_batch("ROLLBACK TO workflow_revision")?;
    }
    conn.execute_batch("RELEASE workflow_revision")?;
    done
}

fn newest(conn: &Connection, workflow_id: &str) -> Result<Option<(String, u32, String)>> {
    Ok(conn
        .query_row(
            "SELECT id, revision, digest FROM workflow_revisions
              WHERE workflow_id = ?1 ORDER BY revision DESC LIMIT 1",
            [workflow_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?)
}

/// Adds `workflow` to its history when it differs from the newest revision, and gives the
/// revision that holds it.
pub fn record(
    conn: &Connection,
    workflow: &Workflow,
    author: &WorkflowAuthor,
    at: DateTime<Utc>,
) -> Result<String> {
    let definition = definition(workflow)?;
    let digest = digest(&definition)?;
    let place = place(workflow)?;
    let next = match newest(conn, &workflow.id)? {
        Some((id, _, known)) if known == digest => {
            // Moved as it is: the present revision follows its workflow, past ones stay.
            conn.execute(
                "UPDATE workflow_revisions SET place = ?2 WHERE id = ?1 AND place <> ?2",
                params![id, place],
            )?;
            return Ok(id);
        }
        Some((_, revision, _)) => revision + 1,
        None => 1,
    };
    let revision = ArchivedWorkflowRevision {
        id: uuid::Uuid::new_v4().to_string(),
        workflow_id: workflow.id.clone(),
        revision: next,
        place,
        author_kind: author.kind,
        author: author.name.clone(),
        restored_from: author.restored_from,
        created_at: at,
        files: BTreeMap::new(),
    };
    write(conn, &revision, definition, &digest)?;
    Ok(revision.id)
}

/// Writes `revision` with `definition` as its files.
fn write(
    conn: &Connection,
    revision: &ArchivedWorkflowRevision,
    definition: Value,
    digest: &str,
) -> Result<()> {
    whole(conn, || {
        conn.execute(
            "INSERT INTO workflow_revisions (id, workflow_id, revision, digest, author_kind,
            author, restored_from, created_at, place)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                revision.id,
                revision.workflow_id,
                revision.revision,
                digest,
                serde_json::to_value(revision.author_kind)?.as_str(),
                revision.author,
                revision.restored_from,
                revision.created_at.to_rfc3339(),
                revision.place,
            ],
        )?;
        for (path, content) in pack(definition)? {
            let sha = sha256(&content);
            conn.execute(
                "INSERT OR IGNORE INTO workflow_revision_blobs (sha256, content) VALUES (?1, ?2)",
                params![sha, content],
            )?;
            conn.execute(
                "INSERT INTO workflow_revision_files (revision_id, path, sha256)
             VALUES (?1, ?2, ?3)",
                params![revision.id, path, sha],
            )?;
        }
        Ok(())
    })
}

/// The history of every workflow here, for an archive of the whole Kronn.
pub fn exported(conn: &Connection) -> Result<WorkflowHistory> {
    let revisions = conn
        .prepare(
            "SELECT r.id, r.workflow_id, r.revision, r.place, r.author_kind, r.author,
                    r.restored_from, r.created_at
               FROM workflow_revisions r JOIN workflows w ON w.id = r.workflow_id
              ORDER BY r.workflow_id, r.revision",
        )?
        .query_map([], |row| {
            let kind: String = row.get(4)?;
            Ok(ArchivedWorkflowRevision {
                id: row.get(0)?,
                workflow_id: row.get(1)?,
                revision: row.get(2)?,
                place: row.get(3)?,
                author_kind: serde_json::from_value(Value::String(kind))
                    .unwrap_or(WorkflowAuthorKind::Unknown),
                author: row.get(5)?,
                restored_from: row.get(6)?,
                created_at: parse_dt(row.get(7)?),
                files: BTreeMap::new(),
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let mut history = WorkflowHistory {
        revisions,
        ..Default::default()
    };
    let mut text = conn.prepare("SELECT content FROM workflow_revision_blobs WHERE sha256 = ?1")?;
    for revision in &mut history.revisions {
        revision.files = hashes(conn, &revision.id)?;
        for sha in revision.files.values() {
            if !history.texts.contains_key(sha) {
                let content = text.query_row([sha], |row| row.get(0))?;
                history.texts.insert(sha.clone(), content);
            }
        }
    }
    Ok(history)
}

/// A revision of an archive, with what it held read as a workflow.
pub struct Returning {
    pub revision: ArchivedWorkflowRevision,
    pub workflow: Workflow,
}

/// The revisions of `current` in an archive, oldest first, and how many cannot be read.
pub fn returning(history: &WorkflowHistory, current: &Workflow) -> Result<(Vec<Returning>, usize)> {
    let (mut read, mut unreadable) = (Vec::new(), 0);
    let mut numbers = std::collections::HashSet::new();
    let own = history.revisions.iter();
    for revision in own.filter(|revision| revision.workflow_id == current.id) {
        let (project, scope): (Option<String>, Option<WorkflowProjectScope>) =
            serde_json::from_str(&revision.place)
                .context("a revision does not say where its workflow was")?;
        anyhow::ensure!(
            revision.revision > 0 && numbers.insert(revision.revision),
            "revision {} of « {} » is there twice",
            revision.revision,
            current.name
        );
        let mut files = Files::new();
        for (path, sha) in &revision.files {
            let text = history.texts.get(sha).filter(|text| sha256(text) == *sha);
            let text = text.with_context(|| {
                format!(
                    "« {path} » of revision {} of « {} » is missing or damaged",
                    revision.revision, current.name
                )
            })?;
            files.insert(path.clone(), text.clone());
        }
        match put_back(current, &files) {
            Ok(workflow) => read.push(Returning {
                revision: ArchivedWorkflowRevision {
                    place: serde_json::to_string(&(project, scope))?,
                    ..revision.clone()
                },
                workflow,
            }),
            Err(_) => unreadable += 1,
        }
    }
    read.sort_by_key(|returning| returning.revision.revision);
    Ok((read, unreadable))
}

/// Gives a workflow its history back. One that has revisions the archive does not know
/// keeps its own, and answers `false`.
pub fn restore(conn: &Connection, workflow_id: &str, returning: &[Returning]) -> Result<bool> {
    let here: Vec<String> = conn
        .prepare("SELECT id FROM workflow_revisions WHERE workflow_id = ?1")?
        .query_map([workflow_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let known: std::collections::HashSet<&str> =
        returning.iter().map(|r| r.revision.id.as_str()).collect();
    if here.iter().any(|id| !known.contains(id.as_str())) {
        return Ok(returning.is_empty());
    }
    let mut taken = conn.prepare("SELECT 1 FROM workflow_revisions WHERE id = ?1")?;
    for one in returning {
        if taken.exists([&one.revision.id])? {
            continue;
        }
        // Approvals are no part of a definition: none comes back this way.
        let definition = definition(&one.workflow)?;
        let digest = digest(&definition)?;
        write(conn, &one.revision, definition, &digest)?;
    }
    Ok(true)
}

/// The revision that holds the stored definition, made when the workflow is older than its
/// history. `None` when the workflow is gone.
pub fn current(conn: &Connection, workflow_id: &str) -> Result<Option<String>> {
    let Some(stored) = super::workflows::get_workflow(conn, workflow_id)? else {
        return Ok(None);
    };
    let before = WorkflowAuthor::new(WorkflowAuthorKind::Unknown, None);
    record(conn, &stored, &before, stored.updated_at).map(Some)
}

/// The newest revision equal to `workflow`: what a run froze may be older than the row.
pub fn matching(conn: &Connection, workflow: &Workflow) -> Result<Option<String>> {
    let digest = digest(&definition(workflow)?)?;
    let find = || {
        conn.query_row(
            "SELECT id FROM workflow_revisions WHERE workflow_id = ?1 AND digest = ?2
              ORDER BY revision DESC LIMIT 1",
            params![workflow.id, digest],
            |row| row.get::<_, String>(0),
        )
        .optional()
    };
    if let Some(id) = find()? {
        return Ok(Some(id));
    }
    current(conn, &workflow.id)?;
    Ok(find()?)
}

/// Runs `write` and records what the row holds after it, or undoes both.
pub(super) fn recorded(
    conn: &Connection,
    workflow_id: &str,
    author: &WorkflowAuthor,
    write: impl FnOnce() -> Result<bool>,
) -> Result<bool> {
    whole(conn, || {
        current(conn, workflow_id)?;
        let written = write()?;
        if written {
            // Read back: the write gives steps their ids and keeps some stored fields.
            if let Some(stored) = super::workflows::get_workflow(conn, workflow_id)? {
                record(conn, &stored, author, Utc::now())?;
            }
        }
        Ok(written)
    })
}

const SUMMARY: &str = "SELECT r.id, r.revision, r.author_kind, r.author, r.restored_from,
        r.created_at,
        (SELECT COUNT(*) FROM workflow_runs w WHERE w.workflow_revision_id = r.id)
   FROM workflow_revisions r";

fn summary(row: &rusqlite::Row) -> rusqlite::Result<WorkflowRevisionSummary> {
    let kind: String = row.get(2)?;
    Ok(WorkflowRevisionSummary {
        id: row.get(0)?,
        revision: row.get(1)?,
        author_kind: serde_json::from_value(Value::String(kind))
            .unwrap_or(WorkflowAuthorKind::Unknown),
        author: row.get(3)?,
        restored_from: row.get(4)?,
        created_at: parse_dt(row.get(5)?),
        runs: row.get(6)?,
        changed: Vec::new(),
    })
}

fn hashes(conn: &Connection, revision_id: &str) -> Result<BTreeMap<String, String>> {
    let mut statement = conn.prepare_cached(
        "SELECT path, sha256 FROM workflow_revision_files WHERE revision_id = ?1",
    )?;
    let hashes = statement
        .query_map([revision_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(hashes)
}

/// Fills `changed` of each revision, given newest first.
fn compare(conn: &Connection, revisions: &mut [WorkflowRevisionSummary]) -> Result<()> {
    let mut before: Option<BTreeMap<String, String>> = None;
    for revision in revisions.iter_mut().rev() {
        let files = hashes(conn, &revision.id)?;
        if let Some(before) = &before {
            let gone = before.keys().filter(|path| !files.contains_key(*path));
            let new = files
                .iter()
                .filter(|(path, sha)| before.get(*path) != Some(sha))
                .map(|(path, _)| path);
            revision.changed = gone.chain(new).cloned().collect();
            revision.changed.sort();
        }
        before = Some(files);
    }
    Ok(())
}

/// Who reads a history.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// A person, or an agent with full access.
    Any,
    /// An agent held to projects: what was written while the workflow lived elsewhere is
    /// not its to read, not even the names of the files.
    Scoped,
}

/// The place a revision must come from to be read; `None` for any. Without its workflow,
/// nothing says where a history may be read: an empty place, which no revision has.
fn place_read(conn: &Connection, workflow_id: &str, reader: Reader) -> Result<Option<String>> {
    if reader == Reader::Any {
        return Ok(None);
    }
    let stored = super::workflows::get_workflow(conn, workflow_id)?;
    stored.as_ref().map_or(Ok(String::new()), place).map(Some)
}

/// Newest first.
pub fn list(
    conn: &Connection,
    workflow_id: &str,
    reader: Reader,
) -> Result<Vec<WorkflowRevisionSummary>> {
    let place = place_read(conn, workflow_id, reader)?;
    let mut revisions = conn
        .prepare(&format!(
            "{SUMMARY} WHERE r.workflow_id = ?1 AND (?2 IS NULL OR r.place = ?2)
              ORDER BY r.revision DESC"
        ))?
        .query_map(params![workflow_id, place], summary)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    compare(conn, &mut revisions)?;
    Ok(revisions)
}

pub struct Past {
    pub summary: WorkflowRevisionSummary,
    pub files: Files,
}

pub fn get(
    conn: &Connection,
    workflow_id: &str,
    revision: u32,
    reader: Reader,
) -> Result<Option<Past>> {
    let place = place_read(conn, workflow_id, reader)?;
    // With the one kept before it, which says what changed.
    let mut found = conn
        .prepare(&format!(
            "{SUMMARY} WHERE r.workflow_id = ?1 AND r.revision <= ?2
                AND (?3 IS NULL OR r.place = ?3)
              ORDER BY r.revision DESC LIMIT 2"
        ))?
        .query_map(params![workflow_id, revision, place], summary)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    compare(conn, &mut found)?;
    let Some(summary) = found.into_iter().next().filter(|r| r.revision == revision) else {
        return Ok(None);
    };
    let files = conn
        .prepare(
            "SELECT f.path, b.content FROM workflow_revision_files f
               JOIN workflow_revision_blobs b ON b.sha256 = f.sha256
              WHERE f.revision_id = ?1",
        )?
        .query_map([&summary.id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Files>>()?;
    Ok(Some(Past { summary, files }))
}

/// `current` with the definition of a revision in place of its own.
pub fn put_back(current: &Workflow, files: &Files) -> Result<Workflow> {
    let mut restored = unpack(files)?;
    let kept = serde_json::to_value(current)?;
    let fields = restored
        .as_object_mut()
        .context("a workflow is an object")?;
    for name in LOCAL {
        if let Some(value) = kept.get(name) {
            fields.insert(name.to_string(), value.clone());
        }
    }
    serde_json::from_value(restored).context("This revision cannot be read by this Kronn")
}

fn drop_unused_blobs(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM workflow_revision_blobs WHERE NOT EXISTS (
            SELECT 1 FROM workflow_revision_files f
             WHERE f.sha256 = workflow_revision_blobs.sha256)",
        [],
    )?;
    Ok(())
}

pub fn forget(conn: &Connection, workflow_id: &str) -> Result<()> {
    let gone = conn.execute(
        "DELETE FROM workflow_revisions WHERE workflow_id = ?1",
        [workflow_id],
    )?;
    if gone > 0 {
        drop_unused_blobs(conn)?;
    }
    Ok(())
}

/// A person takes one past revision out, a value written by mistake for instance. `false`
/// when there is none, or when it is the newest: the workflow still holds that one.
pub fn delete(conn: &Connection, workflow_id: &str, revision: u32) -> Result<bool> {
    let gone = conn.execute(
        "DELETE FROM workflow_revisions WHERE workflow_id = ?1 AND revision = ?2
            AND revision < (SELECT MAX(revision) FROM workflow_revisions WHERE workflow_id = ?1)",
        params![workflow_id, revision],
    )?;
    if gone > 0 {
        drop_unused_blobs(conn)?;
    }
    Ok(gone > 0)
}

/// Keeps the `kept` newest revisions of each workflow, and any a run executed or froze for
/// a sub-workflow. Revisions of a workflow that is gone go too.
pub fn prune(conn: &Connection, kept: u32) -> Result<usize> {
    let gone = conn.execute(
        "DELETE FROM workflow_revisions WHERE id IN (
            SELECT r.id FROM (
                SELECT id, workflow_id, ROW_NUMBER() OVER (
                    PARTITION BY workflow_id ORDER BY revision DESC) AS rank
                  FROM workflow_revisions) r
             WHERE NOT EXISTS (SELECT 1 FROM workflows w WHERE w.id = r.workflow_id)
                OR (r.rank > ?1
                    AND NOT EXISTS (SELECT 1 FROM workflow_runs u
                                     WHERE u.workflow_revision_id = r.id)
                    AND NOT EXISTS (SELECT 1 FROM workflow_run_pins p
                                     WHERE p.kind = 'workflow_revision'
                                       AND p.content_json = r.id)))",
        params![kept.max(1)],
    )?;
    if gone > 0 {
        drop_unused_blobs(conn)?;
    }
    Ok(gone)
}
