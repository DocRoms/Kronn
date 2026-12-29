mod tickets;
pub use tickets::*;

use std::str::FromStr;

use crate::core::uplink::{ExecutionOf, TaskExecutionLookup};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::models::{
    AddPlanningBlockerRequest, AgentType, AssignPlanningTaskRequest, CreatePlanningDodItem,
    CreatePlanningTaskLink, CreatePlanningTaskRequest, DiscussionPlan,
    LinkPlanningDiscussionRequest, MessageTargetKind, ModelTier, PlanningActor, PlanningActorKind,
    PlanningAssignee, PlanningAssigneeInput, PlanningAssigneeRole, PlanningAssigneeSource,
    PlanningAwaitingMerge, PlanningDependencySummary, PlanningDiscussionRelation, PlanningDodItem,
    PlanningDodVerification, PlanningLiveCheck, PlanningPlacement, PlanningPlanStats,
    PlanningTaskChange, PlanningTaskDetail, PlanningTaskEvent, PlanningTaskLink,
    PlanningTaskListQuery, PlanningTaskListResponse, PlanningTaskPriority, PlanningTaskStatus,
    PlanningTaskSummary, PlanningTicket, PlanningWorkspaceSummary, TaskExecutionStatus,
    UnassignPlanningTaskRequest, UnlinkPlanningDiscussionRequest, UpdatePlanningDodItemRequest,
    UpdatePlanningTaskRequest,
};

fn parse_dt(value: String) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&value)
        .map(|date| date.with_timezone(&Utc))
        .unwrap_or_else(|_| Utc::now())
}

/// A transaction that is nesting-aware: it runs a real `BEGIN`/`COMMIT` when the
/// connection is in autocommit, or a `SAVEPOINT`/`RELEASE` when it is already
/// inside a transaction. This lets a mutation fn (create/update/link) be called
/// standalone OR composed inside a larger transaction (e.g. the planning-proposal
/// decision applies task mutation + item state + receipt atomically) without the
/// "cannot start a transaction within a transaction" error. Rolls back on drop
/// unless `commit()` was called. Derefs to `Connection` so bodies are unchanged.
struct NestableTx<'c> {
    conn: &'c Connection,
    savepoint: bool,
    committed: bool,
}

impl<'c> NestableTx<'c> {
    fn begin(conn: &'c Connection) -> Result<Self> {
        let savepoint = !conn.is_autocommit();
        conn.execute_batch(if savepoint {
            "SAVEPOINT planning_mut"
        } else {
            "BEGIN"
        })?;
        Ok(Self {
            conn,
            savepoint,
            committed: false,
        })
    }

    fn begin_immediate(conn: &'c Connection) -> Result<Self> {
        let savepoint = !conn.is_autocommit();
        conn.execute_batch(if savepoint {
            "SAVEPOINT planning_mut"
        } else {
            "BEGIN IMMEDIATE"
        })?;
        Ok(Self {
            conn,
            savepoint,
            committed: false,
        })
    }

    fn commit(mut self) -> Result<()> {
        self.conn.execute_batch(if self.savepoint {
            "RELEASE planning_mut"
        } else {
            "COMMIT"
        })?;
        self.committed = true;
        Ok(())
    }
}

impl Drop for NestableTx<'_> {
    fn drop(&mut self) {
        if !self.committed {
            let _ = self.conn.execute_batch(if self.savepoint {
                "ROLLBACK TO planning_mut; RELEASE planning_mut"
            } else {
                "ROLLBACK"
            });
        }
    }
}

impl std::ops::Deref for NestableTx<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn
    }
}

fn validate_actor(actor: &PlanningActor) -> Result<()> {
    if actor.kind == PlanningActorKind::Agent
        && actor.id.as_deref().is_none_or(|id| id.trim().is_empty())
    {
        bail!("Agent task changes must identify the acting agent");
    }
    Ok(())
}

fn validate_title(title: &str) -> Result<()> {
    let length = title.chars().count();
    if !(1..=240).contains(&length) {
        bail!("Task title must be 1-240 characters");
    }
    Ok(())
}

fn normalized_idempotency_key(request: &CreatePlanningTaskRequest) -> Result<Option<&str>> {
    match request.idempotency_key.as_deref() {
        Some(key) => {
            let key = key.trim();
            if key.is_empty() || key.chars().count() > 240 {
                bail!("Planning task idempotency keys must be 1-240 characters");
            }
            Ok(Some(key))
        }
        None => Ok(None),
    }
}

fn normalized_create_discussion_id(request: &CreatePlanningTaskRequest) -> Result<Option<&str>> {
    match request.discussion_id.as_deref() {
        Some(discussion_id) => {
            let discussion_id = discussion_id.trim();
            if discussion_id.is_empty() {
                bail!("Discussion ID must not be empty");
            }
            Ok(Some(discussion_id))
        }
        None => Ok(None),
    }
}

pub const MAX_DOD_ITEMS: usize = 200;
pub const MAX_DOD_CHARS: usize = 500;

/// Keep the submitted text out of error responses, including the agent log.
#[derive(Debug)]
pub enum InvalidDod {
    TooMany(usize),
    Sentence { item: usize, length: usize },
}

impl std::fmt::Display for InvalidDod {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Task not saved. Definition of Done item ")?;
        match self {
            Self::TooMany(count) => write!(
                f,
                "{} exceeds the list limit of {MAX_DOD_ITEMS} ({count} submitted).",
                MAX_DOD_ITEMS + 1
            ),
            Self::Sentence { item, length } => write!(
                f,
                "{item} must be nonblank and at most {MAX_DOD_CHARS} characters (length {length})."
            ),
        }
    }
}

impl std::error::Error for InvalidDod {}

fn validate_dod(items: &[CreatePlanningDodItem]) -> Result<()> {
    if items.len() > MAX_DOD_ITEMS {
        bail!(InvalidDod::TooMany(items.len()));
    }
    for (index, item) in items.iter().enumerate() {
        let length = item.sentence.chars().count();
        if length > MAX_DOD_CHARS || item.sentence.trim().is_empty() {
            bail!(InvalidDod::Sentence {
                item: index + 1,
                length
            });
        }
    }
    Ok(())
}

fn validate_links(links: &[CreatePlanningTaskLink]) -> Result<()> {
    if links.len() > 100 {
        bail!("A task cannot contain more than 100 links");
    }
    for link in links {
        if link.label.trim().is_empty() || link.label.chars().count() > 200 {
            bail!("Task link labels must be 1-200 characters");
        }
        let url = link.url.trim();
        if url.len() > 2_048
            || !(url.starts_with("https://")
                || url.starts_with("http://")
                || url.starts_with("file://"))
        {
            bail!("Task links must use http://, https:// or file://");
        }
    }
    Ok(())
}

fn normalize_tags(tags: &[String]) -> Result<Vec<String>> {
    if tags.len() > 50 {
        bail!("A task cannot contain more than 50 tags");
    }
    let mut normalized = Vec::new();
    for tag in tags {
        let value = tag.trim();
        if value.is_empty() || value.chars().count() > 80 {
            bail!("Task tags must be 1-80 characters");
        }
        if !normalized
            .iter()
            .any(|existing: &String| existing.eq_ignore_ascii_case(value))
        {
            normalized.push(value.to_string());
        }
    }
    Ok(normalized)
}

fn create_request_fingerprint(
    request: &CreatePlanningTaskRequest,
    parent_id: Option<&str>,
    tags: &[String],
    discussion_id: Option<&str>,
) -> Result<String> {
    let mut project_ids = request.project_ids.clone();
    project_ids.sort();
    project_ids.dedup();
    let mut normalized_tags = tags
        .iter()
        .map(|tag| tag.to_lowercase())
        .collect::<Vec<_>>();
    normalized_tags.sort();
    let definition_of_done = request
        .definition_of_done
        .iter()
        .map(|item| {
            serde_json::json!({
                "sentence": item.sentence.trim(),
                "completed": item.completed,
            })
        })
        .collect::<Vec<_>>();
    let links = request
        .links
        .iter()
        .map(|link| {
            serde_json::json!({
                "label": link.label.trim(),
                "url": link.url.trim(),
            })
        })
        .collect::<Vec<_>>();
    let mut canonical_value = serde_json::json!({
        "title": request.title.trim(),
        "description": request.description,
        "status": request.status,
        "priority": request.priority,
        "parent_id": parent_id,
        "project_ids": project_ids,
        "tags": normalized_tags,
        "definition_of_done": definition_of_done,
        "links": links,
    });
    // Preserve the pre-discussion-target fingerprint byte-for-byte when the
    // optional field is absent, so retries created by older clients remain
    // valid after this additive API change.
    if let Some(discussion_id) = discussion_id {
        canonical_value
            .as_object_mut()
            .context("Planning task fingerprint must be an object")?
            .insert(
                "discussion_id".to_string(),
                serde_json::Value::String(discussion_id.to_string()),
            );
    }
    let canonical = serde_json::to_vec(&canonical_value)?;
    let digest: String = Sha256::digest(canonical)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(format!("v1:{digest}"))
}

pub use crate::db::task_reference::lookup_task_id;
use crate::db::task_reference::{ensure_task_exists, resolve_task_id};

/// The `(id, reference)` of the task created under an idempotency key, so a
/// caller can tell "already created" apart from a content conflict.
pub fn task_by_idempotency_key(conn: &Connection, key: &str) -> Result<Option<(String, String)>> {
    Ok(conn
        .query_row(
            "SELECT id, task_number FROM planning_tasks WHERE idempotency_key = ?1",
            [key.trim()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?
        .map(|(id, number)| (id, format!("KT-{number}"))))
}

/// `(idempotency_key, id, reference)` of every task whose key starts with
/// `prefix`, read-only. A range scan, so `%` or `_` in the prefix match
/// literally and the key index serves it.
pub fn tasks_by_idempotency_prefix(
    conn: &Connection,
    prefix: &str,
) -> Result<Vec<(String, String, String)>> {
    let Some(last) = prefix.chars().last() else {
        bail!("An idempotency key prefix cannot be empty");
    };
    let Some(next) = char::from_u32(last as u32 + 1) else {
        bail!("Unsupported idempotency key prefix");
    };
    let upper = format!("{}{next}", &prefix[..prefix.len() - last.len_utf8()]);
    let mut stmt = conn.prepare(
        "SELECT idempotency_key, id, task_number FROM planning_tasks
         WHERE idempotency_key >= ?1 AND idempotency_key < ?2
         ORDER BY idempotency_key",
    )?;
    let rows = stmt.query_map(params![prefix, upper], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            format!("KT-{}", row.get::<_, i64>(2)?),
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn ensure_parent_is_valid(conn: &Connection, task_id: Option<&str>, parent_id: &str) -> Result<()> {
    ensure_task_exists(conn, parent_id)?;
    if task_id == Some(parent_id) {
        bail!("A task cannot be its own parent");
    }
    if let Some(task_id) = task_id {
        let creates_cycle: bool = conn.query_row(
            "WITH RECURSIVE ancestors(id) AS (
                SELECT parent_id FROM planning_tasks WHERE id = ?1
                UNION ALL
                SELECT planning_tasks.parent_id
                FROM planning_tasks
                JOIN ancestors ON planning_tasks.id = ancestors.id
                WHERE planning_tasks.parent_id IS NOT NULL
             )
             SELECT EXISTS(SELECT 1 FROM ancestors WHERE id = ?2)",
            params![parent_id, task_id],
            |row| row.get(0),
        )?;
        if creates_cycle {
            bail!("Task hierarchy cycle detected");
        }
    }
    Ok(())
}

fn insert_event(
    conn: &Connection,
    task_id: &str,
    action: &str,
    actor: &PlanningActor,
    changes: serde_json::Value,
) -> Result<()> {
    validate_actor(actor)?;
    conn.execute(
        "INSERT INTO planning_task_events
         (id, task_id, action, actor_kind, actor_id, actor_session_id, changes_json,
          source_message_id, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            Uuid::new_v4().to_string(),
            task_id,
            action,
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

/// Compact event payload for an update: only the fields the caller actually
/// supplied, without the null-for-untouched noise or a copy of the actor
/// (already stored in dedicated columns). Keeps `task_changes` lean.
fn compact_update_changes(request: &UpdatePlanningTaskRequest) -> Result<serde_json::Value> {
    let mut changes = serde_json::Map::new();
    if let Some(value) = request.title.as_ref() {
        changes.insert("title".into(), serde_json::to_value(value)?);
    }
    if let Some(value) = request.description.as_ref() {
        changes.insert("description".into(), serde_json::to_value(value)?);
    }
    if let Some(value) = request.status.as_ref() {
        changes.insert("status".into(), serde_json::to_value(value)?);
    }
    if let Some(value) = request.priority.as_ref() {
        changes.insert("priority".into(), serde_json::to_value(value)?);
    }
    // Option<Option<_>>: an outer Some means the field was provided; the inner
    // value serializes to null when the caller clears it.
    if let Some(value) = request.parent_id.as_ref() {
        changes.insert("parent_id".into(), serde_json::to_value(value)?);
    }
    if let Some(value) = request.blocked_reason.as_ref() {
        changes.insert("blocked_reason".into(), serde_json::to_value(value)?);
    }
    if let Some(value) = request.rank.as_ref() {
        changes.insert("rank".into(), serde_json::to_value(value)?);
    }
    if let Some(value) = request.project_ids.as_ref() {
        changes.insert("project_ids".into(), serde_json::to_value(value)?);
    }
    if let Some(value) = request.tags.as_ref() {
        changes.insert("tags".into(), serde_json::to_value(value)?);
    }
    if let Some(value) = request.definition_of_done.as_ref() {
        changes.insert("definition_of_done".into(), serde_json::to_value(value)?);
    }
    if let Some(value) = request.links.as_ref() {
        changes.insert("links".into(), serde_json::to_value(value)?);
    }
    Ok(serde_json::Value::Object(changes))
}

/// KT-2243 — the task's latest execution that is not terminal, as
/// `(execution id, status)`: a task that runs is never archived from under it.
pub fn live_execution_of_task(
    conn: &Connection,
    task_id: &str,
) -> Result<Option<(String, String)>> {
    // The terminal set comes from `is_terminal`, so a new status cannot drift
    // from it; an unknown status counts as live and keeps the task.
    let mut statement = conn.prepare(
        "SELECT id, status FROM task_executions
          WHERE task_id = ?1
          ORDER BY created_at DESC, id DESC",
    )?;
    let rows = statement.query_map([task_id], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (id, status) = row?;
        let live = !matches!(
            crate::models::TaskExecutionStatus::from_str(&status),
            Ok(parsed) if parsed.is_terminal()
        );
        if live {
            return Ok(Some((id, status)));
        }
    }
    Ok(None)
}

fn rebalance_priority_band(
    conn: &Connection,
    priority: PlanningTaskPriority,
    moved_task_id: &str,
) -> Result<()> {
    let ids = {
        let mut statement = conn.prepare(
            "SELECT id
             FROM planning_tasks
             WHERE priority = ?1 AND status NOT IN ('done', 'archived')
             ORDER BY rank,
                      CASE WHEN id = ?2 THEN 1 ELSE 0 END,
                      task_number",
        )?;

        statement
            .query_map(params![priority.as_str(), moved_task_id], |row| {
                row.get::<_, String>(0)
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (index, id) in ids.iter().enumerate() {
        conn.execute(
            "UPDATE planning_tasks SET rank = ?2 WHERE id = ?1",
            params![id, (index as i64 + 1) * 1024],
        )?;
    }
    Ok(())
}

/// KT-2352 — the projects a task worker runs on: the task's own, when it names
/// any. A task's listed projects also count the rooms that plan it, so a task of
/// another project, planned in a room, would read as both and run nowhere.
pub fn worker_projects(
    conn: &Connection,
    task: &crate::models::PlanningTaskDetail,
) -> Result<Vec<String>> {
    worker_projects_of(conn, &task.summary)
}

/// [`worker_projects`] from a task summary.
pub fn worker_projects_of(
    conn: &Connection,
    task: &crate::models::PlanningTaskSummary,
) -> Result<Vec<String>> {
    let own = load_string_list(
        conn,
        "SELECT project_id FROM planning_task_projects WHERE task_id = ?1 ORDER BY project_id",
        &task.id,
    )?;
    Ok(if own.is_empty() {
        task.project_ids.clone()
    } else {
        own
    })
}

fn replace_projects(conn: &Connection, task_id: &str, project_ids: &[String]) -> Result<()> {
    conn.execute(
        "DELETE FROM planning_task_projects WHERE task_id = ?1",
        [task_id],
    )?;
    for project_id in project_ids {
        conn.execute(
            "INSERT INTO planning_task_projects (task_id, project_id) VALUES (?1, ?2)",
            params![task_id, project_id],
        )
        .with_context(|| format!("Unknown project: {project_id}"))?;
    }
    Ok(())
}

/// KT-2210 — what an update's answer says when it kept a board tag.
pub const KEPT_BOARD_TAGS_NOTE: &str =
    "board tag kept: the task leaves the board when it is done, \
     or when a human removes the tag";

/// KT-2210 — a task board's rows leave the board tag out of a task's tags
/// (every card carries it), so an agent that writes a row's tags back would
/// take the task off its board. A tag replacement that is not a human's keeps
/// the tag of each board the open task is a card of: a board whose stored
/// order lists it. A human removes one on purpose. Returns the tags it kept,
/// within the tag cap.
fn keep_board_tags(
    conn: &Connection,
    task_id: &str,
    current: &[String],
    tags: &mut Vec<String>,
) -> Result<Vec<String>> {
    let mut kept = Vec::new();
    for tag in current {
        if tags.iter().any(|asked| asked.eq_ignore_ascii_case(tag)) {
            continue;
        }
        let is_a_card: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_board_orders o,
                                  json_each(CASE WHEN json_valid(o.task_ids)
                                                 THEN o.task_ids ELSE '[]' END) card
                            WHERE o.tag = ?1 COLLATE NOCASE AND card.value = ?2)",
            params![tag, task_id],
            |row| row.get(0),
        )?;
        if is_a_card {
            tags.push(tag.clone());
            kept.push(tag.clone());
        }
    }
    if tags.len() > 50 {
        // The cap holds after the board tags are put back.
        bail!(
            "A task cannot contain more than 50 tags, board tags kept included ({})",
            kept.join(", ")
        );
    }
    Ok(kept)
}

fn replace_tags(conn: &Connection, task_id: &str, tags: &[String]) -> Result<()> {
    conn.execute(
        "DELETE FROM planning_task_tags WHERE task_id = ?1",
        [task_id],
    )?;
    for tag in tags {
        conn.execute(
            "INSERT INTO planning_task_tags (task_id, tag) VALUES (?1, ?2)",
            params![task_id, tag],
        )?;
    }
    Ok(())
}

/// KT-1254 — the one refusal for every way an agent could set, remove or tick a
/// live check without being the principal: it says nothing about which proof
/// was missing.
const LIVE_CHECK_REFUSAL: &str = "A post-integration DoD check cannot be set, removed or \
     ticked except by a human or the principal of the task's execution. Retry from the \
     principal's active turn in the parent discussion or ask a human to review the check. \
     If the latest execution failed or was cancelled, only a human can review it.";

/// KT-1254 — a live check is the principal's call, never its worker's: a human
/// may always act, an agent only as the CLI session of the parent room of this
/// task's execution, or a principal proven by the execution tools.
/// `after_integration` widens "live execution" to
/// the latest one, because the check is ticked once the execution is `Done`.
fn ensure_live_check_principal(
    conn: &Connection,
    task_id: Option<&str>,
    actor: &PlanningActor,
    after_integration: bool,
) -> Result<()> {
    if actor.kind != PlanningActorKind::Agent {
        return Ok(());
    }
    let refused = || anyhow::anyhow!(LIVE_CHECK_REFUSAL);
    // A bridge token's body names any session it has read: only a principal
    // proven against the token itself passes (`live_check_principal`).
    if actor.token_declared {
        return Err(refused());
    }
    let (Some(task_id), Some(agent), Some(session_id)) = (
        task_id,
        actor.id.as_deref().map(str::trim),
        actor.session_id.as_deref().map(str::trim),
    ) else {
        return Err(refused());
    };
    let session = crate::db::discussion_sessions::find_active_session(conn, agent, session_id)?
        .ok_or_else(refused)?;
    let execution = if after_integration {
        ExecutionOf::LatestForTask
    } else {
        ExecutionOf::ActiveForTask
    };
    let execution =
        (crate::core::uplink::required::<TaskExecutionLookup>()?.0)(conn, task_id, execution)?
            .ok_or_else(refused)?;
    if matches!(
        execution.status,
        TaskExecutionStatus::Cancelled | TaskExecutionStatus::Failed
    ) || session.disc_id != execution.parent_discussion_id
        || execution.worker_cli_session_id == Some(session.id)
    {
        return Err(refused());
    }
    Ok(())
}

/// KT-1254 — a task that was closed while a live check was ticked is open again
/// once that check is unticked: the proof is owed once more.
fn reopen_for_unticked_live_check(
    conn: &Connection,
    task_id: &str,
    actor: &PlanningActor,
) -> Result<()> {
    let reopened = conn.execute(
        "UPDATE planning_tasks SET status = 'in_progress', updated_at = ?2
          WHERE id = ?1 AND status = 'done'",
        params![task_id, Utc::now().to_rfc3339()],
    )?;
    if reopened > 0 {
        insert_event(
            conn,
            task_id,
            "status",
            actor,
            serde_json::json!({ "status": "in_progress", "via": "live_check_unticked" }),
        )?;
    }
    Ok(())
}

/// `import_evidence` is `Some` only for a trusted discussion import: the live
/// checks are then restored as they were exported (declared, and ticked with
/// their evidence at the same position), without a principal session.
///
/// Returns the `(id, sentence)` of every item the replace removed, so the
/// caller can record them in its event (KT-1291): a removed item is otherwise
/// gone with its sentence.
fn replace_dod(
    conn: &Connection,
    task_id: &str,
    items: &[CreatePlanningDodItem],
    actor: &PlanningActor,
    import_evidence: Option<&[Option<String>]>,
    latest_principal: bool,
) -> Result<Vec<(String, String)>> {
    // The API proves the latest execution's principal in this transaction.
    // Only an active principal can change the contract. Once integrated the
    // principal can still withdraw evidence, as with a single-item write.
    let authorize = |after_integration: bool| -> Result<()> {
        if !latest_principal {
            return ensure_live_check_principal(conn, Some(task_id), actor, after_integration);
        }
        if !after_integration
            && (crate::core::uplink::required::<TaskExecutionLookup>()?.0)(
                conn,
                task_id,
                ExecutionOf::LatestForTask,
            )?
            .is_none_or(|execution| execution.status.is_terminal())
        {
            bail!(LIVE_CHECK_REFUSAL);
        }
        Ok(())
    };
    let existing_ids = load_string_list(
        conn,
        "SELECT id FROM planning_task_dod_items
         WHERE task_id = ?1 ORDER BY position, id",
        task_id,
    )?;
    let existing_set = existing_ids
        .iter()
        .map(String::as_str)
        .collect::<std::collections::HashSet<_>>();
    let mut retained_ids = std::collections::HashSet::new();
    let now = Utc::now().to_rfc3339();
    for (position, item) in items.iter().enumerate() {
        let requested_id = item
            .id
            .as_deref()
            .filter(|id| existing_set.contains(id) && !retained_ids.contains(*id));
        let fallback_id = existing_ids
            .get(position)
            .map(String::as_str)
            .filter(|id| !retained_ids.contains(*id));
        if let Some(existing_id) = requested_id.or(fallback_id) {
            retained_ids.insert(existing_id.to_string());
            let (stored_mode, stored_completed, stored_evidence): (String, bool, Option<String>) =
                conn.query_row(
                    "SELECT verification, completed, evidence
                       FROM planning_task_dod_items WHERE id = ?1",
                    [existing_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?;
            let stored_mode = PlanningDodVerification::from_db(&stored_mode);
            let mode = item.verification.unwrap_or(stored_mode);
            if mode != stored_mode {
                authorize(false)?;
            }
            let unticked_live_check = stored_mode == PlanningDodVerification::PostIntegration
                && mode == PlanningDodVerification::PostIntegration
                && stored_completed
                && !item.completed;
            if unticked_live_check {
                // Same gate as `update_dod_item`: dropping a proof is the
                // principal's call, and the proof goes with it.
                authorize(true)?;
            }
            // The evidence follows the tick (KT-1262): kept while the item stays
            // ticked in the same mode, dropped by an untick or a mode change so
            // a stale proof can never tick the item under another contract.
            let kept_evidence = (mode == stored_mode && item.completed)
                .then_some(stored_evidence)
                .flatten();
            if mode == PlanningDodVerification::PostIntegration {
                // Ticked only through `update_dod_item`, with evidence: an
                // array replace may keep a tick that carries evidence, never
                // create one.
                if item.completed && kept_evidence.is_none() {
                    bail!(
                        "A post-integration DoD item cannot be ticked without evidence; \
                         use task_update_dod with `evidence` once the check ran"
                    );
                }
            } else if stored_mode == PlanningDodVerification::PostIntegration
                && item.completed
                && !stored_completed
            {
                bail!(
                    "A post-integration DoD item cannot be downgraded to a worker check \
                     and ticked in the same write"
                );
            }
            conn.execute(
                "UPDATE planning_task_dod_items
                 SET sentence = ?3, completed = ?4, position = ?5, updated_at = ?6,
                     verification = ?7, evidence = ?8
                 WHERE id = ?1 AND task_id = ?2",
                params![
                    existing_id,
                    task_id,
                    item.sentence.trim(),
                    item.completed,
                    position as i64,
                    now,
                    mode.as_str(),
                    kept_evidence,
                ],
            )?;
            if unticked_live_check {
                reopen_for_unticked_live_check(conn, task_id, actor)?;
            }
        } else {
            let mode = item.verification.unwrap_or_default();
            let mut evidence: Option<String> = None;
            if mode == PlanningDodVerification::PostIntegration {
                match import_evidence {
                    None => {
                        authorize(false)?;
                        if item.completed {
                            bail!("A post-integration DoD item cannot be ticked without evidence");
                        }
                    }
                    Some(imported) => {
                        if item.completed {
                            evidence = imported
                                .get(position)
                                .cloned()
                                .flatten()
                                .map(|evidence| evidence.trim().to_string())
                                .filter(|evidence| !evidence.is_empty());
                            if evidence.is_none() {
                                bail!(
                                    "A post-integration DoD item cannot be ticked without evidence"
                                );
                            }
                        }
                    }
                }
            }
            conn.execute(
                "INSERT INTO planning_task_dod_items
                 (id, task_id, sentence, completed, position, created_at, updated_at,
                  verification, evidence)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6, ?7, ?8)",
                params![
                    Uuid::new_v4().to_string(),
                    task_id,
                    item.sentence.trim(),
                    item.completed,
                    position as i64,
                    now,
                    mode.as_str(),
                    evidence,
                ],
            )?;
        }
    }
    let mut removed = Vec::new();
    for obsolete_id in existing_ids
        .iter()
        .filter(|id| !retained_ids.contains(id.as_str()))
    {
        let (removed_mode, removed_sentence): (String, String) = conn.query_row(
            "SELECT verification, sentence FROM planning_task_dod_items WHERE id = ?1",
            [obsolete_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if PlanningDodVerification::from_db(&removed_mode)
            == PlanningDodVerification::PostIntegration
        {
            authorize(false)?;
        }
        conn.execute(
            "DELETE FROM planning_task_dod_items WHERE id = ?1 AND task_id = ?2",
            params![obsolete_id, task_id],
        )?;
        removed.push((obsolete_id.clone(), removed_sentence));
    }
    Ok(removed)
}

fn replace_links(conn: &Connection, task_id: &str, links: &[CreatePlanningTaskLink]) -> Result<()> {
    conn.execute(
        "DELETE FROM planning_task_links WHERE task_id = ?1",
        [task_id],
    )?;
    for (position, link) in links.iter().enumerate() {
        conn.execute(
            "INSERT INTO planning_task_links (id, task_id, label, url, position)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                Uuid::new_v4().to_string(),
                task_id,
                link.label.trim(),
                link.url.trim(),
                position as i64,
            ],
        )?;
    }
    Ok(())
}

fn load_string_list(conn: &Connection, sql: &str, id: &str) -> Result<Vec<String>> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map([id], |row| row.get(0))?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}

/// KT-154 — which tasks an assignee load covers: one task, or every task linked
/// to a discussion plan (a fixed number of queries either way).
#[derive(Clone, Copy)]
enum AssigneeScope<'a> {
    Task(&'a str),
    Discussion(&'a str),
}

impl AssigneeScope<'_> {
    fn value(&self) -> &str {
        match self {
            Self::Task(id) | Self::Discussion(id) => id,
        }
    }

    /// SQL predicate on `<alias>.task_id`, bound to `?1`.
    fn predicate(&self, alias: &str) -> String {
        match self {
            Self::Task(_) => format!("{alias}.task_id = ?1"),
            Self::Discussion(_) => format!(
                "{alias}.task_id IN (
                     SELECT task_id FROM planning_task_discussions WHERE discussion_id = ?1)"
            ),
        }
    }
}

fn assignee_kind_str(kind: MessageTargetKind) -> &'static str {
    match kind {
        MessageTargetKind::DiscussionAgent => "discussion_agent",
        MessageTargetKind::Agent => "agent",
        MessageTargetKind::Cli => "cli",
    }
}

fn assignee_kind_from_str(value: &str) -> Result<MessageTargetKind> {
    match value {
        "discussion_agent" => Ok(MessageTargetKind::DiscussionAgent),
        "agent" => Ok(MessageTargetKind::Agent),
        "cli" => Ok(MessageTargetKind::Cli),
        _ => bail!("Unknown planning assignee kind: {value}"),
    }
}

fn same_assignee_identity(left: &PlanningAssignee, right: &PlanningAssignee) -> bool {
    left.kind == right.kind
        && left.agent_type == right.agent_type
        && left.connection_id == right.connection_id
        && left.cli_session_id == right.cli_session_id
}

/// KT-154 — the assignees of the tasks in `scope`, grouped by task id.
///
/// Manual rows come from `planning_task_assignees` in assignment order. The
/// worker of the task's latest live TaskExecution (non-terminal, worker chosen)
/// is derived from `task_executions` and appended — or, when the same identity
/// was also assigned by hand, folded into that manual row — so the plan shows
/// who is on a task without anyone having to assign it.
fn load_assignees(
    conn: &Connection,
    scope: AssigneeScope<'_>,
) -> Result<std::collections::HashMap<String, Vec<PlanningAssignee>>> {
    // Same ordinal definition as `discussion_sessions::cli_session_ordinal`:
    // the rank by id among the provider's sessions of the room, left rows kept.
    const ORDINAL: &str = "(SELECT COUNT(*) FROM discussion_sessions o
                            WHERE o.disc_id = s.disc_id AND o.agent_type = s.agent_type
                              AND o.id <= s.id)";
    let mut grouped: std::collections::HashMap<String, Vec<PlanningAssignee>> =
        std::collections::HashMap::new();

    let manual_sql = format!(
        "SELECT a.task_id, a.target_kind, a.agent_type, a.connection_id,
                a.cli_session_id, a.role, {ORDINAL}
           FROM planning_task_assignees a
           LEFT JOIN discussion_sessions s ON s.id = a.cli_session_id
          WHERE {}
          ORDER BY a.task_id, a.id",
        scope.predicate("a")
    );
    let manual_rows = {
        let mut statement = conn.prepare(&manual_sql)?;

        statement
            .query_map([scope.value()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<i64>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (task_id, kind, agent_type, connection_id, cli_session_id, role, ordinal) in manual_rows {
        grouped.entry(task_id).or_default().push(PlanningAssignee {
            kind: assignee_kind_from_str(&kind)?,
            agent_type: crate::db::agent_values::parse_agent_type(&agent_type)?,
            connection_id,
            cli_session_id,
            cli_ordinal: cli_session_id
                .map(|_| ordinal)
                .filter(|ordinal| *ordinal > 0),
            role: role
                .as_deref()
                .map(PlanningAssigneeRole::from_str)
                .transpose()?,
            source: PlanningAssigneeSource::Manual,
            tier: None,
            execution_id: None,
            execution_status: None,
        });
    }

    let execution_sql = format!(
        "SELECT e.task_id, e.id, e.status, e.worker_target_kind, e.worker_agent_type,
                e.worker_connection_id, e.worker_cli_session_id, e.worker_model_tier,
                {ORDINAL}
           FROM task_executions e
           LEFT JOIN discussion_sessions s ON s.id = e.worker_cli_session_id
          WHERE e.worker_agent_type IS NOT NULL
            AND e.status NOT IN ('Done', 'Failed', 'Cancelled')
            AND {}
          ORDER BY e.task_id, e.created_at DESC, e.id DESC",
        scope.predicate("e")
    );
    let execution_rows = {
        let mut statement = conn.prepare(&execution_sql)?;

        statement
            .query_map([scope.value()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<i64>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut seen_executions = std::collections::HashSet::new();
    for (
        task_id,
        execution_id,
        status,
        kind,
        agent_type,
        connection_id,
        cli_session_id,
        tier,
        ordinal,
    ) in execution_rows
    {
        // Rows are newest first: only the latest live execution of a task counts.
        if !seen_executions.insert(task_id.clone()) {
            continue;
        }
        // A persisted status or agent type this build cannot read is skipped, not
        // fatal: the plan must keep rendering.
        let Ok(execution_status) =
            serde_json::from_value::<TaskExecutionStatus>(serde_json::Value::String(status))
        else {
            continue;
        };
        let Ok(agent_type) = crate::db::agent_values::parse_agent_type(&agent_type) else {
            continue;
        };
        let kind = match kind.as_deref() {
            Some(kind) => match assignee_kind_from_str(kind) {
                Ok(kind) => kind,
                Err(_) => continue,
            },
            None => MessageTargetKind::Agent,
        };
        let worker = PlanningAssignee {
            kind,
            agent_type,
            connection_id,
            cli_session_id,
            cli_ordinal: cli_session_id
                .map(|_| ordinal)
                .filter(|ordinal| *ordinal > 0),
            role: Some(PlanningAssigneeRole::Owner),
            source: PlanningAssigneeSource::Execution,
            tier: match tier.as_deref() {
                Some("economy") => Some(ModelTier::Economy),
                Some("default") => Some(ModelTier::Default),
                Some("reasoning") => Some(ModelTier::Reasoning),
                _ => None,
            },
            execution_id: Some(execution_id),
            execution_status: Some(execution_status),
        };
        let assignees = grouped.entry(task_id).or_default();
        match assignees
            .iter_mut()
            .find(|manual| same_assignee_identity(manual, &worker))
        {
            Some(manual) => {
                manual.tier = worker.tier;
                manual.execution_id = worker.execution_id;
                manual.execution_status = worker.execution_status;
            }
            None => assignees.push(worker),
        }
    }
    Ok(grouped)
}

/// Validate an assignee identity against the KT-116 typed regime and resolve
/// nothing implicitly: a `cli` identity must name the exact session, the two
/// native kinds must not, and a `Custom` provider must pin its connection.
fn validate_assignee_input(conn: &Connection, input: &PlanningAssigneeInput) -> Result<()> {
    match input.kind {
        MessageTargetKind::Cli => {
            let Some(session_id) = input.cli_session_id else {
                bail!("A cli assignee must name its exact session (cli_session_id)");
            };
            let found: Option<String> = conn
                .query_row(
                    "SELECT agent_type FROM discussion_sessions WHERE id = ?1",
                    [session_id],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(found) = found else {
                bail!("CLI session {session_id} not found");
            };
            if found != crate::db::agent_values::format_agent_type(&input.agent_type) {
                bail!("CLI session {session_id} is not a {} session", found);
            }
        }
        MessageTargetKind::DiscussionAgent | MessageTargetKind::Agent => {
            if input.cli_session_id.is_some() {
                bail!("Only a cli assignee can carry a cli_session_id");
            }
        }
    }
    let has_connection = input
        .connection_id
        .as_deref()
        .is_some_and(|id| !id.trim().is_empty());
    if input.agent_type == AgentType::Custom && !has_connection {
        bail!("A Custom assignee must name its connection (connection_id)");
    }
    if input.agent_type != AgentType::Custom && input.connection_id.is_some() {
        bail!("Only a Custom assignee can carry a connection_id");
    }
    Ok(())
}

fn assignee_identity_params(input: &PlanningAssigneeInput) -> (&'static str, String, String, i64) {
    (
        assignee_kind_str(input.kind),
        crate::db::agent_values::format_agent_type(&input.agent_type),
        input.connection_id.clone().unwrap_or_default(),
        input.cli_session_id.unwrap_or(-1),
    )
}

/// KT-154 — assign one agent to a task. Idempotent on the typed identity: the
/// same identity again only updates its role (and is not journalled when
/// nothing changed). Returns whether the stored assignment changed.
fn assign_within(
    conn: &Connection,
    task_id: &str,
    input: &PlanningAssigneeInput,
    actor: &PlanningActor,
    via: Option<&str>,
) -> Result<bool> {
    validate_assignee_input(conn, input)?;
    let (kind, agent_type, connection_id, cli_session_id) = assignee_identity_params(input);
    let existing: Option<(i64, Option<String>)> = conn
        .query_row(
            "SELECT id, role FROM planning_task_assignees
              WHERE task_id = ?1 AND target_kind = ?2 AND agent_type = ?3
                AND COALESCE(connection_id, '') = ?4 AND COALESCE(cli_session_id, -1) = ?5",
            params![task_id, kind, agent_type, connection_id, cli_session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let role = input.role.map(PlanningAssigneeRole::as_str);
    let changed = match existing {
        Some((_, current)) if current.as_deref() == role => false,
        Some((id, _)) => {
            conn.execute(
                "UPDATE planning_task_assignees SET role = ?2 WHERE id = ?1",
                params![id, role],
            )?;
            true
        }
        None => {
            conn.execute(
                "INSERT INTO planning_task_assignees
                 (task_id, target_kind, agent_type, connection_id, cli_session_id, role, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    task_id,
                    kind,
                    agent_type,
                    input.connection_id.as_deref().filter(|id| !id.is_empty()),
                    input.cli_session_id,
                    role,
                    Utc::now().to_rfc3339(),
                ],
            )?;
            true
        }
    };
    if changed {
        let mut changes = serde_json::to_value(input)?;
        if let (Some(via), Some(object)) = (via, changes.as_object_mut()) {
            object.insert("via".into(), serde_json::Value::String(via.into()));
        }
        insert_event(conn, task_id, "assigned", actor, changes)?;
        conn.execute(
            "UPDATE planning_tasks SET updated_at = ?2 WHERE id = ?1",
            params![task_id, Utc::now().to_rfc3339()],
        )?;
    }
    Ok(changed)
}

pub fn assign_task(
    conn: &Connection,
    task_reference: &str,
    request: &AssignPlanningTaskRequest,
) -> Result<PlanningTaskDetail> {
    let task_id = resolve_task_id(conn, task_reference)?;
    validate_actor(&request.actor)?;
    let transaction = NestableTx::begin(conn)?;
    let naming_itself = request.assignee.is_none();
    let mut assignee = match request.assignee.clone() {
        Some(assignee) => assignee,
        None => actor_assignee(&transaction, &request.actor)?.context(
            "The acting agent is not a joined CLI session, so it cannot assign itself; \
             name the assignee (kind, agent_type, cli_session_id) instead",
        )?,
    };
    if assignee.role.is_none() {
        assignee.role = request.role;
    }
    // An agent putting itself on a task is, by default, the one doing it.
    if naming_itself && assignee.role.is_none() {
        assignee.role = Some(PlanningAssigneeRole::Owner);
    }
    assign_within(&transaction, &task_id, &assignee, &request.actor, None)?;
    transaction.commit()?;
    get_task(conn, &task_id)?.context("Assigned planning task disappeared")
}

pub fn unassign_task(
    conn: &Connection,
    task_reference: &str,
    request: &UnassignPlanningTaskRequest,
) -> Result<PlanningTaskDetail> {
    let task_id = resolve_task_id(conn, task_reference)?;
    validate_actor(&request.actor)?;
    let transaction = NestableTx::begin(conn)?;
    let assignee = match request.assignee.clone() {
        Some(assignee) => assignee,
        None => actor_assignee(&transaction, &request.actor)?.context(
            "The acting agent is not a joined CLI session, so it cannot unassign itself; \
             name the assignee (kind, agent_type, cli_session_id) instead",
        )?,
    };
    let (kind, agent_type, connection_id, cli_session_id) = assignee_identity_params(&assignee);
    let removed = transaction.execute(
        "DELETE FROM planning_task_assignees
          WHERE task_id = ?1 AND target_kind = ?2 AND agent_type = ?3
            AND COALESCE(connection_id, '') = ?4 AND COALESCE(cli_session_id, -1) = ?5",
        params![task_id, kind, agent_type, connection_id, cli_session_id],
    )?;
    if removed == 0 {
        bail!("Planning assignee not found on this task");
    }
    insert_event(
        &transaction,
        &task_id,
        "unassigned",
        &request.actor,
        serde_json::to_value(&assignee)?,
    )?;
    transaction.execute(
        "UPDATE planning_tasks SET updated_at = ?2 WHERE id = ?1",
        params![task_id, Utc::now().to_rfc3339()],
    )?;
    transaction.commit()?;
    get_task(conn, &task_id)?.context("Unassigned planning task disappeared")
}

/// KT-154 — the agent behind an AGENT-kind actor, as the exact typed identity
/// it can be assigned under. Only a joined CLI whose durable source session
/// resolves to a live `discussion_sessions` row qualifies: a provider name
/// alone would conflate two Codex CLIs, so an unresolvable actor is not
/// auto-assigned (it can still assign itself explicitly).
fn actor_assignee(
    conn: &Connection,
    actor: &PlanningActor,
) -> Result<Option<PlanningAssigneeInput>> {
    if actor.kind != PlanningActorKind::Agent {
        return Ok(None);
    }
    let (Some(agent_id), Some(session_id)) = (actor.id.as_deref(), actor.session_id.as_deref())
    else {
        return Ok(None);
    };
    let row: Option<(i64, String)> = conn
        .query_row(
            "SELECT id, agent_type FROM discussion_sessions
              WHERE session_id = ?1 AND status != 'left'
              ORDER BY id DESC LIMIT 1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((cli_session_id, agent_type)) = row else {
        return Ok(None);
    };
    let Ok(agent_type) = crate::db::agent_values::parse_agent_type(&agent_type) else {
        return Ok(None);
    };
    // The actor id is the provider the bridge reported; a mismatch means the
    // session id does not belong to this actor — never guess.
    if !agent_id.eq_ignore_ascii_case(&crate::db::agent_values::format_agent_type(&agent_type)) {
        return Ok(None);
    }
    Ok(Some(PlanningAssigneeInput {
        kind: MessageTargetKind::Cli,
        agent_type,
        connection_id: None,
        cli_session_id: Some(cli_session_id),
        role: None,
    }))
}

/// KT-1519 — the integrated-but-unmerged marker of the tasks `scope` selects
/// (a fixed SQL predicate over `t` taking the single `?1` bind).
fn load_awaiting_merge(
    conn: &Connection,
    scope: &str,
    bind: &str,
) -> Result<std::collections::HashMap<String, PlanningAwaitingMerge>> {
    let mut statement = conn.prepare(&format!(
        "SELECT t.id, t.awaiting_merge_branch, COALESCE(t.awaiting_merge_sha, '')
           FROM planning_tasks t
          WHERE {scope} AND t.status = 'in_progress' AND t.awaiting_merge_branch IS NOT NULL"
    ))?;
    let rows = statement
        .query_map([bind], |row| {
            Ok((
                row.get::<_, String>(0)?,
                PlanningAwaitingMerge {
                    branch: row.get(1)?,
                    sha: row.get(2)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<std::collections::HashMap<_, _>>>()?;
    Ok(rows)
}

/// KT-1254 — the unticked post-integration DoD items, grouped by task. `scope`
/// is a fixed SQL predicate over `t` (the task) taking the single `?1` bind.
fn load_live_checks(
    conn: &Connection,
    scope: &str,
    bind: &str,
) -> Result<std::collections::HashMap<String, Vec<PlanningLiveCheck>>> {
    let mut statement = conn.prepare(&format!(
        "SELECT d.task_id, d.id, d.sentence
           FROM planning_task_dod_items d
           JOIN planning_tasks t ON t.id = d.task_id
          WHERE {scope}
            AND d.verification = 'post_integration' AND d.completed = 0
          ORDER BY d.task_id, d.position"
    ))?;
    let rows = statement
        .query_map([bind], |row| {
            Ok((
                row.get::<_, String>(0)?,
                PlanningLiveCheck {
                    dod_id: row.get(1)?,
                    sentence: row.get(2)?,
                },
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut grouped: std::collections::HashMap<String, Vec<PlanningLiveCheck>> =
        std::collections::HashMap::new();
    for (task_id, check) in rows {
        grouped.entry(task_id).or_default().push(check);
    }
    Ok(grouped)
}

fn get_summary(conn: &Connection, task_id: &str) -> Result<Option<PlanningTaskSummary>> {
    let row = conn
        .query_row(
            "SELECT t.id, t.task_number, t.parent_id, p.task_number, p.title,
                    t.title, t.status, t.priority, t.rank, t.created_at, t.updated_at,
                    COUNT(c.id),
                    COALESCE(SUM(CASE WHEN c.status = 'done' THEN 1 ELSE 0 END), 0),
                    (SELECT COUNT(*)
                     FROM planning_task_blockers b
                     JOIN planning_tasks blocker ON blocker.id = b.blocker_task_id
                     WHERE b.task_id = t.id
                       AND blocker.status NOT IN ('done', 'archived')
                       AND NOT (blocker.status = 'in_progress'
                       AND blocker.awaiting_merge_branch IS NOT NULL)),
                    t.pinned
             FROM planning_tasks t
             LEFT JOIN planning_tasks p ON p.id = t.parent_id
             LEFT JOIN planning_tasks c ON c.parent_id = t.id
             WHERE t.id = ?1
             GROUP BY t.id",
            [task_id],
            |row| {
                let status: String = row.get(6)?;
                let priority: String = row.get(7)?;
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, String>(5)?,
                    status,
                    priority,
                    row.get::<_, i64>(8)?,
                    row.get::<_, String>(9)?,
                    row.get::<_, String>(10)?,
                    row.get::<_, i64>(11)?,
                    row.get::<_, i64>(12)?,
                    row.get::<_, i64>(13)?,
                    row.get::<_, bool>(14)?,
                ))
            },
        )
        .optional()?;

    let Some((
        id,
        task_number,
        parent_id,
        parent_task_number,
        parent_title,
        title,
        status,
        priority,
        rank,
        created_at,
        updated_at,
        total_subtasks,
        completed_subtasks,
        blocker_count,
        pinned,
    )) = row
    else {
        return Ok(None);
    };

    let assignees = load_assignees(conn, AssigneeScope::Task(&id))?
        .remove(&id)
        .unwrap_or_default();
    let live_checks = load_live_checks(conn, "t.id = ?1", &id)?
        .remove(&id)
        .unwrap_or_default();
    let awaiting_merge = load_awaiting_merge(conn, "t.id = ?1", &id)?.remove(&id);
    Ok(Some(PlanningTaskSummary {
        assignees,
        live_checks,
        awaiting_merge,
        project_ids: load_string_list(
            conn,
            "SELECT project_id
             FROM planning_task_projects
             WHERE task_id = ?1
             UNION
             SELECT discussions.project_id
             FROM planning_task_discussions
             JOIN discussions
               ON discussions.id = planning_task_discussions.discussion_id
             WHERE planning_task_discussions.task_id = ?1
               AND discussions.project_id IS NOT NULL
             ORDER BY project_id",
            &id,
        )?,
        discussion_ids: load_string_list(
            conn,
            "SELECT discussion_id FROM planning_task_discussions WHERE task_id = ?1 ORDER BY discussion_id",
            &id,
        )?,
        tags: load_string_list(
            conn,
            "SELECT tag FROM planning_task_tags WHERE task_id = ?1 ORDER BY tag COLLATE NOCASE",
            &id,
        )?,
        id,
        reference: format!("KT-{task_number}"),
        parent_id,
        parent_reference: parent_task_number.map(|number| format!("KT-{number}")),
        parent_title,
        title,
        status: PlanningTaskStatus::from_str(&status)?,
        priority: PlanningTaskPriority::from_str(&priority)?,
        rank,
        completed_subtasks: completed_subtasks as u32,
        total_subtasks: total_subtasks as u32,
        blocker_count: blocker_count as u32,
        pinned,
        created_at: parse_dt(created_at),
        updated_at: parse_dt(updated_at),
    }))
}

pub fn create_task(
    conn: &Connection,
    request: &CreatePlanningTaskRequest,
) -> Result<PlanningTaskDetail> {
    create_task_inner(conn, request, None)
}

/// KT-1254 — the discussion import's own door: it restores live checks as they
/// were exported, without a principal session. `evidence` is the exported
/// evidence by DoD position. Only the import code calls this; HTTP and MCP go
/// through `create_task`, which has no such parameter.
pub fn import_task(
    conn: &Connection,
    request: &CreatePlanningTaskRequest,
    evidence: &[Option<String>],
) -> Result<PlanningTaskDetail> {
    create_task_inner(conn, request, Some(evidence))
}

fn create_task_inner(
    conn: &Connection,
    request: &CreatePlanningTaskRequest,
    import_evidence: Option<&[Option<String>]>,
) -> Result<PlanningTaskDetail> {
    validate_title(request.title.trim())?;
    validate_actor(&request.actor)?;
    validate_dod(&request.definition_of_done)?;
    if import_evidence.is_none()
        && request
            .definition_of_done
            .iter()
            .any(|item| item.verification == Some(PlanningDodVerification::PostIntegration))
    {
        // A task being created has no execution, so only a human may declare.
        ensure_live_check_principal(conn, None, &request.actor, false)?;
    }
    validate_links(&request.links)?;
    let idempotency_key = normalized_idempotency_key(request)?;
    let discussion_id = normalized_create_discussion_id(request)?;
    if let Some(discussion_id) = discussion_id {
        let discussion_exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM discussions WHERE id = ?1)",
            [discussion_id],
            |row| row.get(0),
        )?;
        if !discussion_exists {
            bail!("Discussion not found");
        }
    }
    let tags = normalize_tags(&request.tags)?;
    let parent_id = request
        .parent_id
        .as_deref()
        .map(|reference| resolve_task_id(conn, reference))
        .transpose()?;
    if let Some(parent_id) = parent_id.as_deref() {
        ensure_parent_is_valid(conn, None, parent_id)?;
    }
    let idempotency_fingerprint = idempotency_key
        .map(|_| create_request_fingerprint(request, parent_id.as_deref(), &tags, discussion_id))
        .transpose()?;

    // A direct create may race with the retry of the same MCP call. Acquiring
    // the writer lock before the lookup makes the unique-key decision atomic
    // even when two backend connections target the same database.
    let transaction = if idempotency_key.is_some() {
        NestableTx::begin_immediate(conn)?
    } else {
        NestableTx::begin(conn)?
    };
    if let (Some(key), Some(fingerprint)) = (idempotency_key, idempotency_fingerprint.as_deref()) {
        let existing = transaction
            .query_row(
                "SELECT id, idempotency_fingerprint
                 FROM planning_tasks
                 WHERE idempotency_key = ?1",
                [key],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((existing_id, existing_fingerprint)) = existing {
            if existing_fingerprint != fingerprint {
                bail!("Planning task idempotency key was reused with different content");
            }
            transaction.commit()?;
            return get_task(conn, &existing_id)?.context("Idempotent planning task disappeared");
        }
    }

    let id = Uuid::new_v4().to_string();
    let now = Utc::now().to_rfc3339();
    let task_number: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(task_number), 0) + 1 FROM planning_tasks",
        [],
        |row| row.get(0),
    )?;
    let rank: i64 = transaction.query_row(
        "SELECT COALESCE(MAX(rank), 0) + 1024 FROM planning_tasks WHERE priority = ?1",
        [request.priority.as_str()],
        |row| row.get(0),
    )?;
    transaction.execute(
        "INSERT INTO planning_tasks
         (id, task_number, parent_id, title, description, status, priority, rank,
          idempotency_key, idempotency_fingerprint, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
        params![
            id,
            task_number,
            parent_id,
            request.title.trim(),
            request.description,
            request.status.as_str(),
            request.priority.as_str(),
            rank,
            idempotency_key,
            idempotency_fingerprint,
            now,
        ],
    )?;
    replace_projects(&transaction, &id, &request.project_ids)?;
    replace_tags(&transaction, &id, &tags)?;
    // A new task has nothing to remove.
    let _ = replace_dod(
        &transaction,
        &id,
        &request.definition_of_done,
        &request.actor,
        import_evidence,
        false,
    )?;
    replace_links(&transaction, &id, &request.links)?;
    insert_event(
        &transaction,
        &id,
        "created",
        &request.actor,
        serde_json::json!({
            "status": request.status,
            "priority": request.priority,
            "tags": tags,
        }),
    )?;
    if let Some(discussion_id) = discussion_id {
        let position: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1
             FROM planning_task_discussions
             WHERE discussion_id = ?1 AND placement = 'active'",
            [discussion_id],
            |row| row.get(0),
        )?;
        transaction.execute(
            "INSERT INTO planning_task_discussions
             (task_id, discussion_id, placement, is_primary, position, created_at)
             VALUES (?1, ?2, 'active', 0, ?3, ?4)",
            params![id, discussion_id, position, now],
        )?;
        insert_event(
            &transaction,
            &id,
            "discussion_linked",
            &request.actor,
            serde_json::json!({
                "discussion_id": discussion_id,
                "placement": PlanningPlacement::Active,
                "is_primary": false,
                "position": position,
            }),
        )?;
    }
    transaction.commit()?;
    get_task(conn, &id)?.context("Created planning task disappeared")
}

pub fn list_tasks(
    conn: &Connection,
    query: &PlanningTaskListQuery,
) -> Result<PlanningTaskListResponse> {
    // One WHERE clause feeds both the page and the total, so a count can never
    // follow a different definition than the rows it sits next to: archived
    // tasks are out unless asked for, a subtask counts as a task, and a task
    // belongs to a project through a direct link or a linked discussion.
    let mut sql = String::from(" WHERE 1 = 1");
    let mut values: Vec<Value> = Vec::new();

    if let Some(search) = query
        .search
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        sql.push_str(
            " AND (t.title LIKE ? OR t.description LIKE ? OR ('KT-' || t.task_number) LIKE ?)",
        );
        let needle = format!("%{}%", search.trim());
        values.extend([
            Value::Text(needle.clone()),
            Value::Text(needle.clone()),
            Value::Text(needle),
        ]);
    }
    if let Some(status) = query.status {
        sql.push_str(" AND t.status = ?");
        values.push(Value::Text(status.as_str().to_string()));
    } else {
        sql.push_str(" AND t.status <> 'archived'");
    }
    if let Some(priority) = query.priority {
        sql.push_str(" AND t.priority = ?");
        values.push(Value::Text(priority.as_str().to_string()));
    }
    if let Some(project_id) = query.project_id.as_ref() {
        sql.push_str(
            " AND (
                EXISTS (
                    SELECT 1 FROM planning_task_projects p
                    WHERE p.task_id = t.id AND p.project_id = ?
                )
                OR EXISTS (
                    SELECT 1
                    FROM planning_task_discussions td
                    JOIN discussions d ON d.id = td.discussion_id
                    WHERE td.task_id = t.id AND d.project_id = ?
                )
            )",
        );
        values.push(Value::Text(project_id.clone()));
        values.push(Value::Text(project_id.clone()));
    }
    if let Some(discussion_id) = query.discussion_id.as_ref() {
        sql.push_str(
            " AND EXISTS (SELECT 1 FROM planning_task_discussions d WHERE d.task_id = t.id AND d.discussion_id = ?)",
        );
        values.push(Value::Text(discussion_id.clone()));
    }
    if let Some(tag) = query
        .tag
        .as_deref()
        .filter(|value| !value.trim().is_empty())
    {
        sql.push_str(
            " AND EXISTS (SELECT 1 FROM planning_task_tags tt WHERE tt.task_id = t.id AND tt.tag = ? COLLATE NOCASE)",
        );
        values.push(Value::Text(tag.trim().to_string()));
    }
    if let Some(with_discussion) = query.with_discussion {
        sql.push_str(if with_discussion {
            " AND EXISTS (SELECT 1 FROM planning_task_discussions d WHERE d.task_id = t.id)"
        } else {
            " AND NOT EXISTS (SELECT 1 FROM planning_task_discussions d WHERE d.task_id = t.id)"
        });
    }

    let total: i64 = conn.query_row(
        &format!("SELECT COUNT(DISTINCT t.id) FROM planning_tasks t{sql}"),
        params_from_iter(values.iter().cloned()),
        |row| row.get(0),
    )?;
    // The Planning sidebar's group counts: the same WHERE, grouped by project.
    // They describe the whole filtered set, not a page, so they are computed
    // once, on the first page; later pages carry only `total`, and the two
    // fields are left out rather than zeroed so an unfilled count is never read
    // as a real 0.
    let with_group_counts = query.cursor.unwrap_or(0) <= 0 && query.with_counts.unwrap_or(true);
    let mut project_totals = None;
    let mut unassigned_total = None;
    if with_group_counts {
        let mut totals = std::collections::HashMap::new();
        // A task's projects: a direct link or a linked discussion's project, the
        // very set `get_summary` reports as `project_ids`.
        const TASK_PROJECTS: &str = "SELECT task_id, project_id FROM planning_task_projects
             UNION
             SELECT td.task_id, d.project_id
             FROM planning_task_discussions td
             JOIN discussions d ON d.id = td.discussion_id
             WHERE d.project_id IS NOT NULL";
        let mut statement = conn.prepare(&format!(
            "SELECT tp.project_id, COUNT(DISTINCT t.id)
             FROM planning_tasks t
             JOIN ({TASK_PROJECTS}) tp ON tp.task_id = t.id{sql}
             GROUP BY tp.project_id"
        ))?;
        let rows = statement.query_map(params_from_iter(values.iter().cloned()), |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (project_id, count) = row?;
            totals.insert(project_id, count);
        }
        // "General" lists the tasks whose `project_ids` is empty, so it counts
        // exactly those: no direct link and no linked discussion with a project.
        let unassigned: i64 = conn.query_row(
            &format!(
                "SELECT COUNT(DISTINCT t.id) FROM planning_tasks t{sql}
                 AND NOT EXISTS (SELECT 1 FROM ({TASK_PROJECTS}) tp WHERE tp.task_id = t.id)"
            ),
            params_from_iter(values.iter().cloned()),
            |row| row.get(0),
        )?;
        project_totals = Some(totals);
        unassigned_total = Some(unassigned);
    }
    let mut sql = format!("SELECT DISTINCT t.id FROM planning_tasks t{sql}");

    let offset = query.cursor.unwrap_or(0).max(0);
    let limit = query.limit.clamp(1, 100);
    sql.push_str(
        " ORDER BY CASE t.priority
             WHEN 'critical' THEN 0 WHEN 'high' THEN 1
             WHEN 'normal' THEN 2 ELSE 3 END,
           t.rank, t.task_number
         LIMIT ? OFFSET ?",
    );
    values.push(Value::Integer((limit + 1) as i64));
    values.push(Value::Integer(offset));

    let mut statement = conn.prepare(&sql)?;
    let ids = statement
        .query_map(params_from_iter(values), |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let has_more = ids.len() > limit as usize;
    let mut items = Vec::with_capacity(ids.len().min(limit as usize));
    for id in ids.into_iter().take(limit as usize) {
        if let Some(summary) = get_summary(conn, &id)? {
            items.push(summary);
        }
    }
    Ok(PlanningTaskListResponse {
        next_cursor: has_more.then_some(offset + limit as i64),
        total,
        project_totals,
        unassigned_total,
        items,
    })
}

pub fn get_task(conn: &Connection, task_id: &str) -> Result<Option<PlanningTaskDetail>> {
    let task_id = match resolve_task_id(conn, task_id) {
        Ok(id) => id,
        Err(error) if error.to_string().contains("not found") => return Ok(None),
        Err(error) => return Err(error),
    };
    let task_id = task_id.as_str();
    let Some(summary) = get_summary(conn, task_id)? else {
        return Ok(None);
    };
    let (description, blocked_reason) = conn.query_row(
        "SELECT description, blocked_reason FROM planning_tasks WHERE id = ?1",
        [task_id],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
    )?;

    let definition_of_done = {
        let mut statement = conn.prepare(
            "SELECT id, sentence, completed, position, verification, evidence
             FROM planning_task_dod_items WHERE task_id = ?1 ORDER BY position",
        )?;

        statement
            .query_map([task_id], |row| {
                Ok(PlanningDodItem {
                    id: row.get(0)?,
                    sentence: row.get(1)?,
                    completed: row.get(2)?,
                    position: row.get(3)?,
                    verification: PlanningDodVerification::from_db(&row.get::<_, String>(4)?),
                    evidence: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let links = {
        let mut statement = conn.prepare(
            "SELECT id, label, url, position
             FROM planning_task_links WHERE task_id = ?1 ORDER BY position",
        )?;

        statement
            .query_map([task_id], |row| {
                Ok(PlanningTaskLink {
                    id: row.get(0)?,
                    label: row.get(1)?,
                    url: row.get(2)?,
                    position: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let blocker_ids = load_string_list(
        conn,
        "SELECT blocker_task_id FROM planning_task_blockers WHERE task_id = ?1 ORDER BY created_at",
        task_id,
    )?;
    let blocking_ids = load_string_list(
        conn,
        "SELECT task_id FROM planning_task_blockers WHERE blocker_task_id = ?1 ORDER BY created_at",
        task_id,
    )?;
    let mut blockers = Vec::new();
    for id in blocker_ids {
        if let Some(item) = get_summary(conn, &id)? {
            blockers.push(item);
        }
    }
    let mut blocking = Vec::new();
    for id in blocking_ids {
        if let Some(item) = get_summary(conn, &id)? {
            blocking.push(item);
        }
    }
    let subtask_ids = load_string_list(
        conn,
        "SELECT id FROM planning_tasks WHERE parent_id = ?1
         ORDER BY CASE priority
             WHEN 'critical' THEN 0 WHEN 'high' THEN 1
             WHEN 'normal' THEN 2 ELSE 3 END,
           rank, task_number",
        task_id,
    )?;
    let mut subtasks = Vec::new();
    for id in subtask_ids {
        if let Some(item) = get_summary(conn, &id)? {
            subtasks.push(item);
        }
    }
    let events = {
        let mut statement = conn.prepare(
            "SELECT id, action, actor_kind, actor_id, actor_session_id, changes_json,
                    source_message_id, created_at
             FROM planning_task_events WHERE task_id = ?1 ORDER BY created_at DESC, rowid DESC",
        )?;

        statement
            .query_map([task_id], |row| {
                let actor_kind: String = row.get(2)?;
                let changes: String = row.get(5)?;
                Ok(PlanningTaskEvent {
                    id: row.get(0)?,
                    action: row.get(1)?,
                    actor_kind: actor_kind.parse().unwrap_or(PlanningActorKind::Human),
                    actor_id: row.get(3)?,
                    actor_session_id: row.get(4)?,
                    changes: serde_json::from_str(&changes).unwrap_or(serde_json::Value::Null),
                    source_message_id: row.get(6)?,
                    created_at: parse_dt(row.get(7)?),
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let workspaces = {
        let mut statement = conn.prepare(
            "SELECT dw.id, dw.disc_id, dw.branch, dw.state, dw.ownership,
                    ds.agent_type
               FROM discussion_workspaces dw
               LEFT JOIN discussion_sessions ds ON ds.id = dw.session_pk
              WHERE dw.task_id = ?1
              ORDER BY dw.updated_at DESC",
        )?;

        statement
            .query_map([task_id], |row| {
                Ok(PlanningWorkspaceSummary {
                    id: row.get(0)?,
                    disc_id: row.get(1)?,
                    branch: row.get(2)?,
                    state: row.get(3)?,
                    ownership: row.get(4)?,
                    session_agent_type: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };

    let summary_id = summary.id.clone();
    Ok(Some(PlanningTaskDetail {
        summary,
        subtasks,
        description,
        blocked_reason,
        definition_of_done,
        links,
        ticket: ticket_of(conn, &summary_id)?,
        blockers,
        blocking,
        workspaces,
        events,
        kept_board_tags: Vec::new(),
    }))
}

/// The pin of a request that changes nothing else.
fn pin_only(request: &UpdatePlanningTaskRequest) -> Option<bool> {
    let UpdatePlanningTaskRequest {
        title,
        description,
        status,
        priority,
        parent_id,
        blocked_reason,
        rank,
        project_ids,
        tags,
        add_tags,
        remove_tags,
        definition_of_done,
        add_definition_of_done,
        links,
        pinned,
        actor: _,
    } = request;
    let nothing_else = title.is_none()
        && description.is_none()
        && status.is_none()
        && priority.is_none()
        && parent_id.is_none()
        && blocked_reason.is_none()
        && rank.is_none()
        && project_ids.is_none()
        && tags.is_none()
        && add_tags.is_none()
        && remove_tags.is_none()
        && definition_of_done.is_none()
        && add_definition_of_done.is_none()
        && links.is_none();
    pinned.filter(|_| nothing_else)
}

fn set_task_pinned(conn: &Connection, task_id: &str, pinned: bool) -> Result<()> {
    let affected = conn.execute(
        "UPDATE planning_tasks SET pinned = ?2 WHERE id = ?1",
        params![task_id, pinned],
    )?;
    anyhow::ensure!(affected == 1, "Planning task not found");
    Ok(())
}

pub fn update_task(
    conn: &Connection,
    task_reference: &str,
    request: &UpdatePlanningTaskRequest,
) -> Result<PlanningTaskDetail> {
    update_task_as(conn, task_reference, request, false)
}

/// Like `update_dod_item_as`, proof belongs to the enclosing transaction.
pub fn update_task_as(
    conn: &Connection,
    task_reference: &str,
    request: &UpdatePlanningTaskRequest,
    latest_principal: bool,
) -> Result<PlanningTaskDetail> {
    let task_id = resolve_task_id(conn, task_reference)?;
    let task_id = task_id.as_str();
    validate_actor(&request.actor)?;
    if let Some(pinned) = pin_only(request) {
        // A pin is the reader's choice, not a change of the task: no event, no
        // new `updated_at` (KT-1896).
        set_task_pinned(conn, task_id, pinned)?;
        return get_task(conn, task_id)?.context("Planning task not found");
    }
    if let Some(title) = request.title.as_deref() {
        validate_title(title.trim())?;
    }
    let resolved_parent_id = match request.parent_id.as_ref() {
        Some(Some(reference)) => Some(Some(resolve_task_id(conn, reference)?)),
        Some(None) => Some(None),
        None => None,
    };
    if let Some(parent_id) = resolved_parent_id
        .as_ref()
        .and_then(|value| value.as_deref())
    {
        ensure_parent_is_valid(conn, Some(task_id), parent_id)?;
    }
    if let Some(items) = request.definition_of_done.as_ref() {
        validate_dod(items)?;
    }
    if let Some(added) = request.add_definition_of_done.as_ref() {
        if request.definition_of_done.is_some() {
            bail!("`definition_of_done` replaces every criterion: use it alone, or `add_definition_of_done`");
        }
        validate_dod(added)?;
    }
    if let Some(links) = request.links.as_ref() {
        validate_links(links)?;
    }
    let mut tags = request
        .tags
        .as_ref()
        .map(|tags| normalize_tags(tags))
        .transpose()?;
    let edits_tags = request.add_tags.is_some() || request.remove_tags.is_some();
    if edits_tags && tags.is_some() {
        bail!("`tags` replaces every tag: use it alone, or `add_tags` and `remove_tags`");
    }
    let added = normalize_tags(request.add_tags.as_deref().unwrap_or_default())?;
    let removed = normalize_tags(request.remove_tags.as_deref().unwrap_or_default())?;
    if let Some(both) = added
        .iter()
        .find(|tag| removed.iter().any(|gone| gone.eq_ignore_ascii_case(tag)))
    {
        bail!("Tag `{both}` is both added and removed");
    }

    let transaction = NestableTx::begin(conn)?;
    let existing = get_task(&transaction, task_id)?.context("Planning task not found")?;
    if edits_tags {
        // Computed on what this very transaction reads: nothing is lost.
        let mut merged = existing.summary.tags.clone();
        merged.retain(|tag| !removed.iter().any(|gone| gone.eq_ignore_ascii_case(tag)));
        merged.extend(added);
        tags = Some(normalize_tags(&merged)?);
    }
    // The same: added to what this transaction reads. A given id would name an
    // existing criterion, so it is dropped.
    let grown_dod = match request.add_definition_of_done.as_ref() {
        Some(added) if !added.is_empty() => {
            let kept = existing
                .definition_of_done
                .iter()
                .map(|item| CreatePlanningDodItem {
                    id: Some(item.id.clone()),
                    sentence: item.sentence.clone(),
                    completed: item.completed,
                    verification: Some(item.verification),
                });
            let added = added.iter().map(|item| CreatePlanningDodItem {
                id: None,
                ..item.clone()
            });
            let all: Vec<_> = kept.chain(added).collect();
            if all.len() > MAX_DOD_ITEMS {
                bail!(InvalidDod::TooMany(all.len()));
            }
            Some(all)
        }
        _ => None,
    };
    let archives = request.status == Some(PlanningTaskStatus::Archived)
        && existing.summary.status != PlanningTaskStatus::Archived;
    if archives {
        // KT-2243 — read in the transaction that writes the status: an
        // executing task never has its status set from under its worker.
        if let Some((execution_id, execution_status)) =
            live_execution_of_task(&transaction, task_id)?
        {
            bail!(
                "{} cannot be archived while its execution {execution_id} is running \
                 ({execution_status}): cancel the execution or let it finish first",
                existing.summary.reference
            );
        }
    }
    // KT-2230 — its worker starts only on a `todo` task: said now, not after the
    // lane was warmed for an hour.
    if request
        .status
        .is_some_and(|status| status != PlanningTaskStatus::Todo && !archives)
        && request.status != Some(existing.summary.status)
    {
        if let Some((execution_id, execution_status)) =
            live_execution_of_task(&transaction, task_id)?
                .filter(|(_, status)| matches!(status.as_str(), "Pending" | "Provisioning"))
        {
            bail!(
                "{} keeps its status while its execution {execution_id} is being prepared \
                 ({execution_status}): the execution moves it when its worker starts. Cancel \
                 the execution to change it now",
                existing.summary.reference
            );
        }
    }
    let mut kept_board_tags = Vec::new();
    if let Some(tags) = tags.as_mut() {
        // A closed task is no board's card any more.
        let open = !matches!(
            existing.summary.status,
            PlanningTaskStatus::Done | PlanningTaskStatus::Archived
        );
        if open && request.actor.kind != crate::models::PlanningActorKind::Human {
            kept_board_tags = keep_board_tags(&transaction, task_id, &existing.summary.tags, tags)?;
        }
    }
    let should_rebalance = request.rank.is_some()
        || request
            .priority
            .is_some_and(|value| value != existing.summary.priority);
    let title = request
        .title
        .as_deref()
        .unwrap_or(&existing.summary.title)
        .trim();
    let description = request
        .description
        .as_deref()
        .unwrap_or(&existing.description);
    let status = request.status.unwrap_or(existing.summary.status);
    let priority = request.priority.unwrap_or(existing.summary.priority);
    let parent_id = resolved_parent_id.unwrap_or(existing.summary.parent_id.clone());
    let blocked_reason = request
        .blocked_reason
        .clone()
        .unwrap_or(existing.blocked_reason.clone());
    let rank = request.rank.unwrap_or(existing.summary.rank);
    transaction.execute(
        "UPDATE planning_tasks
         SET parent_id = ?2, title = ?3, description = ?4, status = ?5,
             priority = ?6, rank = ?7, blocked_reason = ?8, updated_at = ?9,
             awaiting_merge_branch = CASE WHEN ?5 = 'in_progress'
                 THEN awaiting_merge_branch END,
             awaiting_merge_sha = CASE WHEN ?5 = 'in_progress'
                 THEN awaiting_merge_sha END
         WHERE id = ?1",
        params![
            task_id,
            parent_id,
            title,
            description,
            status.as_str(),
            priority.as_str(),
            rank,
            blocked_reason,
            Utc::now().to_rfc3339(),
        ],
    )?;
    if let Some(pinned) = request.pinned {
        set_task_pinned(&transaction, task_id, pinned)?;
    }
    if let Some(project_ids) = request.project_ids.as_ref() {
        replace_projects(&transaction, task_id, project_ids)?;
    }
    if let Some(tags) = tags.as_ref() {
        replace_tags(&transaction, task_id, tags)?;
    }
    let mut removed_dod = Vec::new();
    if let Some(items) = request.definition_of_done.as_ref().or(grown_dod.as_ref()) {
        removed_dod = replace_dod(
            &transaction,
            task_id,
            items,
            &request.actor,
            None,
            latest_principal,
        )?;
        // KT-1402 — an execution that still owes a delivery adopts the edited
        // DoD in this very transaction, so its worker is never refused for it.
        (crate::core::uplink::required::<crate::core::uplink::TaskDodAdoption>()?.0)(
            &transaction,
            task_id,
            &existing.definition_of_done,
            &crate::models::PlanningActor {
                kind: crate::models::PlanningActorKind::Backend,
                id: Some("orchestrator".to_string()),
                session_id: None,
                source_message_id: None,
                token_declared: false,
            },
        )?;
    }
    if let Some(links) = request.links.as_ref() {
        replace_links(&transaction, task_id, links)?;
    }
    if should_rebalance {
        rebalance_priority_band(&transaction, priority, task_id)?;
    }
    let mut changes = compact_update_changes(request)?;
    if let Some(grown) = grown_dod.as_ref() {
        changes["definition_of_done"] = serde_json::to_value(grown)?;
    }
    if archives {
        // KT-2243 — what « Restore » brings the task back to.
        changes["previous_status"] = serde_json::to_value(existing.summary.status)?;
    }
    if let Some(tags) = tags
        .as_ref()
        .filter(|_| edits_tags || !kept_board_tags.is_empty())
    {
        // The tags written, the board tags kept included (KT-2210).
        changes["tags"] = serde_json::to_value(tags)?;
    }
    if !kept_board_tags.is_empty() {
        changes["kept_board_tags"] = serde_json::to_value(&kept_board_tags)?;
    }
    if !removed_dod.is_empty() {
        // KT-1291 — what the replace removed, with its sentence: the request
        // only lists what stays.
        changes["removed_dod"] = removed_dod
            .iter()
            .map(|(id, sentence)| serde_json::json!({ "id": id, "sentence": sentence }))
            .collect();
    }
    insert_event(&transaction, task_id, "updated", &request.actor, changes)?;
    // KT-154 — an agent that takes a task (→ in_progress) is its owner unless
    // the task already has someone on it or the agent is already assigned.
    if status == PlanningTaskStatus::InProgress
        && existing.summary.status != PlanningTaskStatus::InProgress
    {
        if let Some(mut input) = actor_assignee(&transaction, &request.actor)? {
            input.role = Some(PlanningAssigneeRole::Owner);
            let taken = existing.summary.assignees.iter().any(|assignee| {
                assignee.role != Some(PlanningAssigneeRole::Reviewer)
                    || (assignee.kind == input.kind
                        && assignee.agent_type == input.agent_type
                        && assignee.cli_session_id == input.cli_session_id)
            });
            if !taken {
                assign_within(
                    &transaction,
                    task_id,
                    &input,
                    &request.actor,
                    Some("in_progress"),
                )?;
            }
        }
    }
    transaction.commit()?;
    let mut task = get_task(conn, task_id)?.context("Updated planning task disappeared")?;
    task.kept_board_tags = kept_board_tags;
    Ok(task)
}

/// KT-318 — outcome of the final-checkpoint task CAS. Neither refusal is a hard
/// error: both mean "not durably launchable", so the orchestrator rolls back
/// its whole provisioning commit rather than leaving a task InProgress while
/// its execution is not yet launchable (DoD-8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartTaskCheckpoint {
    /// Exactly one row flipped Todo → InProgress; the caller may commit.
    Started,
    /// The task was not `todo` (already advanced, or a concurrent change).
    NotTodo,
    /// A non-terminal blocker appeared between the read-only pre-check and this
    /// checkpoint.
    BlockedByActive,
}

/// KT-318 — flip a task Todo → InProgress as the FINAL anti-race checkpoint of
/// atomic provisioning. Unlike [`update_task`] it opens NO transaction of its
/// own (it composes inside the orchestrator's single provisioning commit), it
/// is a real compare-and-set (`WHERE status = 'todo'`, exactly one row), and it
/// revalidates in the SAME transaction that no ACTIVE blocker (one whose status
/// is not `done`/`archived`) remains. The transition is journalled with the
/// given backend/system actor. A non-`Started` outcome MUST make the caller
/// roll the whole commit back.
pub fn mark_task_in_progress_within_tx(
    tx: &Connection,
    task_reference: &str,
    actor: &PlanningActor,
) -> Result<StartTaskCheckpoint> {
    validate_actor(actor)?;
    let task_id = resolve_task_id(tx, task_reference)?;
    let active_blockers: i64 = tx.query_row(
        "SELECT COUNT(*)
           FROM planning_task_blockers b
           JOIN planning_tasks blocker ON blocker.id = b.blocker_task_id
          WHERE b.task_id = ?1
            AND blocker.status NOT IN ('done', 'archived')
            AND NOT (blocker.status = 'in_progress'
                       AND blocker.awaiting_merge_branch IS NOT NULL)",
        [task_id.as_str()],
        |row| row.get(0),
    )?;
    if active_blockers > 0 {
        return Ok(StartTaskCheckpoint::BlockedByActive);
    }
    let changed = tx.execute(
        "UPDATE planning_tasks
            SET status = 'in_progress', updated_at = ?2
          WHERE id = ?1 AND status = 'todo'",
        params![task_id, Utc::now().to_rfc3339()],
    )?;
    if changed == 0 {
        return Ok(StartTaskCheckpoint::NotTodo);
    }
    insert_event(
        tx,
        task_id.as_str(),
        "status",
        actor,
        serde_json::json!({ "status": "in_progress", "via": "orchestration_checkpoint" }),
    )?;
    Ok(StartTaskCheckpoint::Started)
}

/// KT-320 — complete the plan task in the SAME transaction that commits the
/// execution's integrated SHA and `Applying → Done` transition. This is a CAS,
/// not a broad task update: if the task is no longer `in_progress`, the caller
/// must roll the integration checkpoint back rather than leave execution/task
/// states disagreeing about completion.
///
/// KT-1262 — a task never completes with an unticked worker DoD item: the
/// caller ticks what the approve verified first, and a remaining one refuses
/// (`Ok(false)`, same as a task that left `in_progress`). Only a pending
/// post-integration live check may stay unticked, and it keeps the task open.
pub fn mark_task_done_within_tx(
    tx: &Connection,
    task_id: &str,
    actor: &PlanningActor,
) -> Result<bool> {
    validate_actor(actor)?;
    if !unticked_worker_dod_within_tx(tx, task_id)?.is_empty() {
        return Ok(false);
    }
    // KT-1254 — a pending principal live check keeps the task open: the code is
    // integrated, but the task closes only when the check is ticked with
    // evidence (`update_dod_item`). Same CAS: the task must still be in progress.
    let pending_live_checks: i64 = tx.query_row(
        "SELECT COUNT(*) FROM planning_task_dod_items
          WHERE task_id = ?1 AND verification = 'post_integration' AND completed = 0",
        [task_id],
        |row| row.get(0),
    )?;
    if pending_live_checks > 0 {
        let in_progress: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM planning_tasks WHERE id = ?1 AND status = 'in_progress')",
            [task_id],
            |row| row.get(0),
        )?;
        if !in_progress {
            return Ok(false);
        }
        insert_event(
            tx,
            task_id,
            "integrated_pending_live_check",
            actor,
            serde_json::json!({
                "status": "in_progress",
                "via": "orchestration_integration",
                "pending_live_checks": pending_live_checks,
            }),
        )?;
        // The change reached the default branch: nothing is awaiting a merge
        // any more, only the live check keeps the task open.
        tx.execute(
            "UPDATE planning_tasks
                SET awaiting_merge_branch = NULL, awaiting_merge_sha = NULL
              WHERE id = ?1",
            [task_id],
        )?;
        return Ok(true);
    }
    let changed = tx.execute(
        "UPDATE planning_tasks
            SET status = 'done', blocked_reason = NULL, updated_at = ?2,
                awaiting_merge_branch = NULL, awaiting_merge_sha = NULL
          WHERE id = ?1 AND status = 'in_progress'",
        params![task_id, Utc::now().to_rfc3339()],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    insert_event(
        tx,
        task_id,
        "status",
        actor,
        serde_json::json!({ "status": "done", "via": "orchestration_integration" }),
    )?;
    Ok(true)
}

/// KT-1519 — the delivery landed on `branch`, which is not the default branch:
/// the task stays open and carries the integrated commit until that branch is
/// merged ([`close_awaiting_merge_within_tx`]) or a human closes it. Same
/// compare-and-swap and unticked-DoD refusal as [`mark_task_done_within_tx`], so
/// the caller rolls the checkpoint back on `Ok(false)`.
pub fn mark_task_awaiting_merge_within_tx(
    tx: &Connection,
    task_id: &str,
    branch: &str,
    sha: &str,
    actor: &PlanningActor,
) -> Result<bool> {
    validate_actor(actor)?;
    if !unticked_worker_dod_within_tx(tx, task_id)?.is_empty() {
        return Ok(false);
    }
    let changed = tx.execute(
        "UPDATE planning_tasks
            SET awaiting_merge_branch = ?2, awaiting_merge_sha = ?3, updated_at = ?4
          WHERE id = ?1 AND status = 'in_progress'",
        params![task_id, branch, sha, Utc::now().to_rfc3339()],
    )?;
    if changed == 0 {
        return Ok(false);
    }
    insert_event(
        tx,
        task_id,
        "integrated_awaiting_merge",
        actor,
        serde_json::json!({
            "status": "in_progress",
            "via": "orchestration_integration",
            "branch": branch,
            "sha": sha,
        }),
    )?;
    Ok(true)
}

/// KT-1519 — a task integrated into a non-default branch, with what tells
/// whether that branch was merged: the integrated commit, and the tags and link
/// URLs that name its GitHub issue or pull request.
#[derive(Debug, Clone)]
pub struct AwaitingMergeTask {
    pub task_id: String,
    pub branch: String,
    pub sha: String,
    pub tags: Vec<String>,
    pub link_urls: Vec<String>,
}

/// KT-2353 — one task a room's worker integrated into a non-default branch,
/// waiting for that branch to be merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoomAwaitingMerge {
    pub task_id: String,
    pub reference: String,
    pub title: String,
    pub branch: String,
    pub sha: String,
    /// Where the integrating worker worked: its run's project, else its worker
    /// room's, never the task's project list as it reads now.
    pub project_id: Option<String>,
    /// The request Kronn itself opened for it, if any (never a link an agent wrote).
    pub published_url: Option<String>,
    /// The tip that request was published at.
    pub published_sha: Option<String>,
}

/// KT-2353 — the tasks this room's own workers integrated and that await a
/// merge, in plan order. A task linked to the room but integrated elsewhere
/// is not the room's to publish.
pub fn room_awaiting_merge(
    conn: &Connection,
    discussion_id: &str,
) -> Result<Vec<RoomAwaitingMerge>> {
    let mut statement = conn.prepare(
        "SELECT t.id, t.awaiting_merge_branch, t.awaiting_merge_sha,
                (SELECT COALESCE(r.project_id, w.project_id) FROM task_executions te
                   JOIN orchestration_runs r ON r.id = te.orchestration_run_id
                   LEFT JOIN discussions w ON w.id = te.sub_discussion_id
                  WHERE te.task_id = t.id AND te.integrated_sha = t.awaiting_merge_sha
                    AND te.parent_discussion_id = ?1
                  ORDER BY te.updated_at DESC LIMIT 1),
                (SELECT e.changes_json FROM planning_task_events e
                  WHERE e.task_id = t.id AND e.action = 'request_published'
                    AND json_extract(e.changes_json, '$.branch') = t.awaiting_merge_branch
                  ORDER BY e.created_at DESC LIMIT 1)
           FROM planning_tasks t
          WHERE t.status = 'in_progress'
            AND t.awaiting_merge_branch IS NOT NULL AND t.awaiting_merge_sha IS NOT NULL
            AND EXISTS(SELECT 1 FROM task_executions te
                        WHERE te.task_id = t.id AND te.integrated_sha = t.awaiting_merge_sha
                          AND te.parent_discussion_id = ?1)
          ORDER BY t.task_number",
    )?;
    let rows = statement
        .query_map([discussion_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, Option<String>>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut tasks = Vec::with_capacity(rows.len());
    for (id, branch, sha, project_id, published) in rows {
        let Some(detail) = get_task(conn, &id)? else {
            continue;
        };
        let published: serde_json::Value = published
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        let field = |name: &str| published.get(name)?.as_str().map(str::to_owned);
        tasks.push(RoomAwaitingMerge {
            task_id: id,
            reference: detail.summary.reference.clone(),
            title: detail.summary.title.clone(),
            branch,
            sha,
            project_id,
            published_url: field("url"),
            published_sha: field("sha"),
        });
    }
    Ok(tasks)
}

/// KT-2353 — record the request Kronn opened for a task's branch: a link the
/// merge sweep reads to close the task once merged, and a `request_published`
/// event, the only provenance the publication trusts.
pub fn record_published_request(
    conn: &Connection,
    task_id: &str,
    label: &str,
    url: &str,
    branch: &str,
    sha: &str,
    actor: &PlanningActor,
) -> Result<()> {
    let transaction = NestableTx::begin(conn)?;
    let known: bool = transaction.query_row(
        "SELECT EXISTS(SELECT 1 FROM planning_task_links WHERE task_id = ?1 AND url = ?2)",
        params![task_id, url],
        |row| row.get(0),
    )?;
    if !known {
        let position: i64 = transaction.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1 FROM planning_task_links WHERE task_id = ?1",
            [task_id],
            |row| row.get(0),
        )?;
        transaction.execute(
            "INSERT INTO planning_task_links (id, task_id, label, url, position)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![Uuid::new_v4().to_string(), task_id, label, url, position],
        )?;
    }
    insert_event(
        &transaction,
        task_id,
        "request_published",
        actor,
        serde_json::json!({"label": label, "url": url, "branch": branch, "sha": sha}),
    )?;
    transaction.commit()?;
    Ok(())
}

/// KT-2353 — the rooms whose own workers integrated a task still awaiting its
/// merge, for the merge sweep to offer each its publication card. An archived
/// room is left alone.
pub fn rooms_with_awaiting_merge(conn: &Connection) -> Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT DISTINCT te.parent_discussion_id FROM task_executions te
           JOIN planning_tasks t ON t.id = te.task_id
           JOIN discussions d ON d.id = te.parent_discussion_id
          WHERE t.status = 'in_progress' AND t.awaiting_merge_branch IS NOT NULL
            AND te.integrated_sha = t.awaiting_merge_sha AND d.archived = 0",
    )?;
    let rows = statement
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

/// KT-1519 — the tasks of `project_id` integrated into a non-default branch.
pub fn list_awaiting_merge(conn: &Connection, project_id: &str) -> Result<Vec<AwaitingMergeTask>> {
    let mut statement = conn.prepare(
        "SELECT t.id, t.awaiting_merge_branch, t.awaiting_merge_sha FROM planning_tasks t
          WHERE t.status = 'in_progress' AND t.awaiting_merge_branch IS NOT NULL
            AND t.awaiting_merge_sha IS NOT NULL
            AND EXISTS(SELECT 1 FROM planning_task_projects p
                        WHERE p.task_id = t.id AND p.project_id = ?1)
          ORDER BY t.task_number",
    )?;
    let rows = statement
        .query_map([project_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut tasks = Vec::with_capacity(rows.len());
    for (task_id, branch, sha) in rows {
        let tags = load_string_list(
            conn,
            "SELECT tag FROM planning_task_tags WHERE task_id = ?1 ORDER BY tag COLLATE NOCASE",
            &task_id,
        )?;
        let link_urls = load_string_list(
            conn,
            "SELECT url FROM planning_task_links WHERE task_id = ?1 ORDER BY position",
            &task_id,
        )?;
        tasks.push(AwaitingMergeTask {
            task_id,
            branch,
            sha,
            tags,
            link_urls,
        });
    }
    Ok(tasks)
}

/// KT-1519 — the merge reached the default branch: close the awaiting-merge
/// task, or leave it open on its pending live check (see
/// [`mark_task_done_within_tx`]). Returns whether the task left the
/// awaiting-merge state.
pub fn close_awaiting_merge_within_tx(
    tx: &Connection,
    task_id: &str,
    actor: &PlanningActor,
) -> Result<bool> {
    let awaiting: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM planning_tasks
                        WHERE id = ?1 AND status = 'in_progress'
                          AND awaiting_merge_branch IS NOT NULL)",
        [task_id],
        |row| row.get(0),
    )?;
    if !awaiting {
        return Ok(false);
    }
    mark_task_done_within_tx(tx, task_id, actor)
}

/// KT-1262 — tick the worker DoD items an approve verified as met and keep the
/// evidence they were verified on. Runs in the transaction that completes the
/// task, so a task never reads `done` while the evidence that exists is missing
/// from its DoD. A post-integration live check is never ticked here: only
/// `update_dod_item` ticks it, with the evidence of the live check itself.
pub fn tick_verified_dod_within_tx(
    tx: &Connection,
    task_id: &str,
    verified: &[(String, String)],
    actor: &PlanningActor,
) -> Result<()> {
    validate_actor(actor)?;
    let now = Utc::now().to_rfc3339();
    for (dod_id, evidence) in verified {
        let evidence: String = evidence.trim().chars().take(2_000).collect();
        if evidence.is_empty() {
            continue;
        }
        let changed = tx.execute(
            "UPDATE planning_task_dod_items
                SET completed = 1, evidence = ?3, updated_at = ?4
              WHERE id = ?1 AND task_id = ?2 AND verification = 'worker'
                AND (completed = 0 OR evidence IS NOT ?3)",
            params![dod_id, task_id, evidence, now],
        )?;
        if changed == 0 {
            continue;
        }
        insert_event(
            tx,
            task_id,
            "dod_updated",
            actor,
            serde_json::json!({
                "dod_id": dod_id,
                "completed": true,
                "verification": "worker",
                "evidence": evidence,
                "via": "orchestration_integration",
            }),
        )?;
    }
    Ok(())
}

/// KT-1262 — the worker DoD items of a task that are still unticked, as
/// `(id, sentence)`. A pending post-integration live check is not one: it is
/// the principal's call after integration and keeps the task open instead.
pub fn unticked_worker_dod_within_tx(
    tx: &Connection,
    task_id: &str,
) -> Result<Vec<(String, String)>> {
    let mut statement = tx.prepare(
        "SELECT id, sentence FROM planning_task_dod_items
          WHERE task_id = ?1 AND completed = 0 AND verification = 'worker'
          ORDER BY position",
    )?;
    let items = statement
        .query_map([task_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(items)
}

/// KT-1254 — the principal declares, at review, that these unticked DoD items
/// are live checks to make after integration. Idempotent; an item already
/// ticked (a proof was recorded) is left alone.
pub fn mark_dod_post_integration(
    conn: &Connection,
    task_id: &str,
    dod_ids: &[String],
    actor: &PlanningActor,
) -> Result<()> {
    validate_actor(actor)?;
    let mut changed_ids = Vec::new();
    for dod_id in dod_ids {
        let changed = conn.execute(
            "UPDATE planning_task_dod_items
                SET verification = 'post_integration', updated_at = ?3
              WHERE id = ?1 AND task_id = ?2 AND completed = 0
                AND verification <> 'post_integration'",
            params![dod_id, task_id, Utc::now().to_rfc3339()],
        )?;
        if changed > 0 {
            changed_ids.push(dod_id.as_str());
        }
    }
    if !changed_ids.is_empty() {
        insert_event(
            conn,
            task_id,
            "dod_verification",
            actor,
            serde_json::json!({
                "dod_ids": changed_ids,
                "verification": "post_integration",
                "via": "review",
            }),
        )?;
    }
    Ok(())
}

/// KT-1291 — outcome of checking the task a review carries a DoD item to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DodCarrierCheck {
    /// The carrier exists, is open and holds the requirement; `reference` is
    /// its canonical `KT-n`.
    Accepted { reference: String },
    /// The carry is refused; the sentence names the precise cause.
    Refused(String),
}

fn normalized_sentence(sentence: &str) -> String {
    sentence
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// KT-1291 — the sentence of DoD item `dod_id` of `task_id`, as it stood when the
/// worker was briefed: the execution's launch-time snapshot first; then, for an
/// execution that predates it, the live row, or the item an `updated` event
/// recorded as removed (or an earlier `dod_carried` event of this same carry).
/// `None` when no record names it — nothing is guessed.
fn dod_sentence_for_carry(
    conn: &Connection,
    task_id: &str,
    execution_id: &str,
    dod_id: &str,
) -> Result<Option<String>> {
    if let Some(sentence) =
        crate::db::execution_activity::execution_dod_sentence(conn, execution_id, dod_id)?
    {
        return Ok(Some(sentence));
    }
    let live: Option<String> = conn
        .query_row(
            "SELECT sentence FROM planning_task_dod_items WHERE id = ?1 AND task_id = ?2",
            params![dod_id, task_id],
            |row| row.get(0),
        )
        .optional()?;
    if live.is_some() {
        return Ok(live);
    }
    let mut statement = conn.prepare(
        "SELECT changes_json FROM planning_task_events
          WHERE task_id = ?1 ORDER BY created_at DESC, rowid DESC",
    )?;
    let payloads = statement
        .query_map([task_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for payload in payloads {
        let Ok(changes) = serde_json::from_str::<serde_json::Value>(&payload) else {
            continue;
        };
        if changes.get("dod_id").and_then(serde_json::Value::as_str) == Some(dod_id) {
            if let Some(sentence) = changes.get("sentence").and_then(serde_json::Value::as_str) {
                return Ok(Some(sentence.to_string()));
            }
        }
        let removed = changes
            .get("removed_dod")
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .find(|item| item.get("id").and_then(serde_json::Value::as_str) == Some(dod_id))
            .and_then(|item| item.get("sentence").and_then(serde_json::Value::as_str));
        if let Some(sentence) = removed {
            return Ok(Some(sentence.to_string()));
        }
    }
    Ok(None)
}

/// KT-1291 — may DoD item `dod_id` of `task_id` (judged in `execution_id`) be
/// carried to `carried_to`? The carrier must be another task that exists, shares
/// a project with `task_id`, is not closed (`done` / `archived`) and holds the
/// requirement: an unticked item with the same sentence. When that sentence
/// cannot be recovered the carry is refused rather than matched against
/// anything.
pub fn check_dod_carrier(
    conn: &Connection,
    task_id: &str,
    execution_id: &str,
    dod_id: &str,
    carried_to: &str,
) -> Result<DodCarrierCheck> {
    let carried_to = carried_to.trim();
    let Some(carrier_id) = lookup_task_id(conn, carried_to)? else {
        return Ok(DodCarrierCheck::Refused(format!(
            "carrier task `{carried_to}` does not exist"
        )));
    };
    if carrier_id == task_id {
        return Ok(DodCarrierCheck::Refused(format!(
            "DoD `{dod_id}` cannot be carried to its own task"
        )));
    }
    let carrier = get_task(conn, &carrier_id)?.context("Carrier task disappeared")?;
    let reference = carrier.summary.reference.clone();
    if matches!(
        carrier.summary.status,
        PlanningTaskStatus::Done | PlanningTaskStatus::Archived
    ) {
        return Ok(DodCarrierCheck::Refused(format!(
            "carrier task `{reference}` is closed ({}); it cannot hold a requirement still owed",
            carrier.summary.status.as_str()
        )));
    }
    let task_projects = load_string_list(
        conn,
        "SELECT project_id FROM planning_task_projects WHERE task_id = ?1",
        task_id,
    )?;
    if !carrier
        .summary
        .project_ids
        .iter()
        .any(|project| task_projects.contains(project))
    {
        return Ok(DodCarrierCheck::Refused(format!(
            "carrier task `{reference}` shares no project with this task"
        )));
    }
    let Some(sentence) = dod_sentence_for_carry(conn, task_id, execution_id, dod_id)? else {
        return Ok(DodCarrierCheck::Refused(format!(
            "the sentence of DoD `{dod_id}` cannot be recovered from the execution or the task \
             history, so carrier `{reference}` cannot be checked against it; declare the \
             sentence on the carrier and restore the item on this task before carrying it"
        )));
    };
    let wanted = normalized_sentence(&sentence);
    if !carrier
        .definition_of_done
        .iter()
        .any(|item| !item.completed && normalized_sentence(&item.sentence) == wanted)
    {
        return Ok(DodCarrierCheck::Refused(format!(
            "carrier task `{reference}` holds no unticked Definition of Done item stating the \
             requirement of `{dod_id}`; add it there first"
        )));
    }
    Ok(DodCarrierCheck::Accepted { reference })
}

/// KT-1291 — detach a carried DoD item from its task and record an event naming
/// the carrier. The event is written even when the item already left the task
/// (the principal removed it before approving); a second carry of an item that
/// already has its event leaves no duplicate.
pub(crate) fn detach_carried_dod(
    conn: &Connection,
    task_id: &str,
    execution_id: &str,
    dod_id: &str,
    carried_to: &str,
    evidence: &str,
    actor: &PlanningActor,
) -> Result<bool> {
    validate_actor(actor)?;
    let Some(sentence) = dod_sentence_for_carry(conn, task_id, execution_id, dod_id)? else {
        bail!("the sentence of DoD `{dod_id}` cannot be recovered; it was not carried");
    };
    let removed = conn.execute(
        "DELETE FROM planning_task_dod_items WHERE id = ?1 AND task_id = ?2",
        params![dod_id, task_id],
    )?;
    if removed == 0 {
        let mut statement = conn.prepare(
            "SELECT changes_json FROM planning_task_events
              WHERE task_id = ?1 AND action = 'dod_carried'",
        )?;
        let already = statement
            .query_map([task_id], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
            .iter()
            .filter_map(|payload| serde_json::from_str::<serde_json::Value>(payload).ok())
            .any(|changes| {
                changes.get("dod_id").and_then(serde_json::Value::as_str) == Some(dod_id)
            });
        if already {
            return Ok(false);
        }
    }
    insert_event(
        conn,
        task_id,
        "dod_carried",
        actor,
        serde_json::json!({
            "dod_id": dod_id,
            "sentence": sentence,
            "carried_to": carried_to,
            "evidence": evidence,
            "via": "review",
        }),
    )?;
    Ok(true)
}

/// KT-1291 — carry the `(dod_id, carried_to, evidence)` items of an approving
/// review: every carrier is re-checked, then every item is detached, all in one
/// transaction (a savepoint when the caller is already in one, as the review
/// checkpoint is), so a carrier that closed since the guard refuses the whole
/// set and a failure part-way detaches nothing. `Some(detail)` is that refusal.
pub fn carry_dod_items(
    conn: &Connection,
    task_id: &str,
    execution_id: &str,
    carried: &[(String, String, String)],
    actor: &PlanningActor,
) -> Result<Option<String>> {
    let transaction = NestableTx::begin(conn)?;
    let mut references = Vec::with_capacity(carried.len());
    for (dod_id, carried_to, _) in carried {
        match check_dod_carrier(&transaction, task_id, execution_id, dod_id, carried_to)? {
            DodCarrierCheck::Accepted { reference } => references.push(reference),
            DodCarrierCheck::Refused(detail) => return Ok(Some(detail)),
        }
    }
    for ((dod_id, _, evidence), reference) in carried.iter().zip(&references) {
        detach_carried_dod(
            &transaction,
            task_id,
            execution_id,
            dod_id,
            reference,
            evidence,
            actor,
        )?;
    }
    transaction.commit()?;
    Ok(None)
}

pub fn update_dod_item(
    conn: &Connection,
    task_reference: &str,
    dod_id: &str,
    request: &UpdatePlanningDodItemRequest,
) -> Result<PlanningTaskDetail> {
    update_dod_item_as(conn, task_reference, dod_id, request, false)
}

/// Whether the DoD item is a post-integration live check.
pub fn dod_item_is_live_check(conn: &Connection, dod_id: &str) -> Result<bool> {
    let mode: Option<String> = conn
        .query_row(
            "SELECT verification FROM planning_task_dod_items WHERE id = ?1",
            params![dod_id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(mode.is_some_and(|mode| {
        PlanningDodVerification::from_db(&mode) == PlanningDodVerification::PostIntegration
    }))
}

/// KT-1954 — `principal_proven`: the caller was authorised as the principal of
/// the task's latest execution by the identities the execution tools accept (a
/// session joined to the parent room, or the room's own agent during its turn).
pub fn update_dod_item_as(
    conn: &Connection,
    task_reference: &str,
    dod_id: &str,
    request: &UpdatePlanningDodItemRequest,
    principal_proven: bool,
) -> Result<PlanningTaskDetail> {
    let task_id = resolve_task_id(conn, task_reference)?;
    validate_actor(&request.actor)?;
    let transaction = NestableTx::begin(conn)?;
    let stored: Option<(String, bool, Option<String>)> = transaction
        .query_row(
            "SELECT verification, completed, evidence
               FROM planning_task_dod_items WHERE id = ?1 AND task_id = ?2",
            params![dod_id, task_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((mode, was_completed, previous_evidence)) = stored else {
        bail!("Definition of Done item not found");
    };
    let live_check =
        PlanningDodVerification::from_db(&mode) == PlanningDodVerification::PostIntegration;
    if live_check && !principal_proven {
        ensure_live_check_principal(&transaction, Some(&task_id), &request.actor, true)?;
    }
    // KT-1254 — a live check is ticked with the principal's evidence, never
    // bare. KT-1262 — one rule for every item: the evidence follows the tick. A
    // tick carrying evidence stores it; re-ticking an already ticked worker item
    // without evidence keeps what the integrating approve recorded; an untick
    // drops it.
    let evidence = request
        .evidence
        .as_deref()
        .map(str::trim)
        .filter(|evidence| !evidence.is_empty());
    if live_check && request.completed && evidence.is_none() {
        bail!(
            "A post-integration DoD item is ticked with non-empty `evidence` from the live check"
        );
    }
    if evidence.is_some_and(|evidence| evidence.chars().count() > 2_000) {
        bail!("DoD evidence must be at most 2000 characters");
    }
    let stored_evidence: Option<String> = if request.completed {
        evidence
            .map(str::to_string)
            .or_else(|| previous_evidence.filter(|_| was_completed && !live_check))
    } else {
        None
    };
    transaction.execute(
        "UPDATE planning_task_dod_items
         SET completed = ?3, evidence = ?5, updated_at = ?4
         WHERE id = ?1 AND task_id = ?2",
        params![
            dod_id,
            task_id,
            request.completed,
            Utc::now().to_rfc3339(),
            stored_evidence,
        ],
    )?;
    insert_event(
        &transaction,
        &task_id,
        "dod_updated",
        &request.actor,
        serde_json::json!({
            "dod_id": dod_id,
            "completed": request.completed,
            "verification": mode,
            "evidence": stored_evidence,
        }),
    )?;
    if live_check && !request.completed {
        reopen_for_unticked_live_check(&transaction, &task_id, &request.actor)?;
    }
    if live_check && request.completed {
        // The last pending live check of an INTEGRATED task closes it: the
        // execution already landed, only this proof was owed.
        let closable: bool = transaction.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_executions
                            WHERE task_id = ?1 AND status = 'Done' AND integrated_sha IS NOT NULL)
                AND NOT EXISTS(SELECT 1 FROM planning_task_dod_items
                                WHERE task_id = ?1 AND verification = 'post_integration'
                                  AND completed = 0)
                AND NOT EXISTS(SELECT 1 FROM planning_tasks
                                WHERE id = ?1 AND awaiting_merge_branch IS NOT NULL)",
            [&task_id],
            |row| row.get(0),
        )?;
        if closable {
            mark_task_done_within_tx(&transaction, &task_id, &request.actor)?;
        }
    }
    transaction.commit()?;
    get_task(conn, &task_id)?.context("Updated planning task disappeared")
}

pub fn link_discussion(
    conn: &Connection,
    task_reference: &str,
    request: &LinkPlanningDiscussionRequest,
) -> Result<DiscussionPlan> {
    let task_id = resolve_task_id(conn, task_reference)?;
    let task_id = task_id.as_str();
    validate_actor(&request.actor)?;
    let discussion_exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM discussions WHERE id = ?1)",
        [&request.discussion_id],
        |row| row.get(0),
    )?;
    if !discussion_exists {
        bail!("Discussion not found");
    }

    let transaction = NestableTx::begin(conn)?;
    let is_primary = request.is_primary && request.placement == PlanningPlacement::Active;
    if is_primary {
        transaction.execute(
            "UPDATE planning_task_discussions
             SET is_primary = 0 WHERE discussion_id = ?1",
            [&request.discussion_id],
        )?;
    }
    let position = match request.position {
        Some(position) => position,
        None => transaction.query_row(
            "SELECT COALESCE(MAX(position), -1) + 1
             FROM planning_task_discussions
             WHERE discussion_id = ?1 AND placement = ?2",
            params![request.discussion_id, request.placement.as_str()],
            |row| row.get(0),
        )?,
    };
    transaction.execute(
        "INSERT INTO planning_task_discussions
         (task_id, discussion_id, placement, is_primary, position, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(task_id, discussion_id) DO UPDATE SET
             placement = excluded.placement,
             is_primary = excluded.is_primary,
             position = excluded.position",
        params![
            task_id,
            request.discussion_id,
            request.placement.as_str(),
            is_primary,
            position,
            Utc::now().to_rfc3339(),
        ],
    )?;
    insert_event(
        &transaction,
        task_id,
        "discussion_linked",
        &request.actor,
        serde_json::json!({
            "discussion_id": request.discussion_id,
            "placement": request.placement,
            "is_primary": is_primary,
            "position": position,
        }),
    )?;
    transaction.commit()?;
    get_discussion_plan(conn, &request.discussion_id)
}

/// KT-594 — detach a task from one discussion's plan.
///
/// The counterpart of `link_discussion`, which had none: a task could be added
/// to a plan and then only be moved between "active" and "later", never taken
/// out. A room that has run for weeks accumulates work that belongs to the next
/// release, and reading its plan means reading past all of it.
///
/// Removing the link removes nothing else. The task keeps its history, its
/// other discussions and its own event trail — including the `discussion_linked`
/// entry that says it was once here, now followed by its unlinking.
pub fn unlink_discussion(
    conn: &Connection,
    task_reference: &str,
    request: &UnlinkPlanningDiscussionRequest,
) -> Result<DiscussionPlan> {
    let task_id = resolve_task_id(conn, task_reference)?;
    let task_id = task_id.as_str();
    validate_actor(&request.actor)?;

    let transaction = conn.unchecked_transaction()?;
    let removed = transaction.execute(
        "DELETE FROM planning_task_discussions
         WHERE task_id = ?1 AND discussion_id = ?2",
        params![task_id, request.discussion_id],
    )?;
    // Not an error: unlinking something already unlinked is the state asked
    // for, and a retry after a lost response must not fail.
    if removed > 0 {
        insert_event(
            &transaction,
            task_id,
            "discussion_unlinked",
            &request.actor,
            serde_json::json!({ "discussion_id": request.discussion_id }),
        )?;
    }
    transaction.commit()?;
    get_discussion_plan(conn, &request.discussion_id)
}

pub fn add_blocker(
    conn: &Connection,
    task_reference: &str,
    request: &AddPlanningBlockerRequest,
) -> Result<PlanningTaskDetail> {
    let task_id = resolve_task_id(conn, task_reference)?;
    let blocker_task_id = resolve_task_id(conn, &request.blocker_task_id)?;
    let task_id = task_id.as_str();
    validate_actor(&request.actor)?;
    if task_id == blocker_task_id {
        bail!("A task cannot block itself");
    }
    let creates_cycle: bool = conn.query_row(
        "WITH RECURSIVE chain(id) AS (
             SELECT blocker_task_id FROM planning_task_blockers WHERE task_id = ?1
             UNION
             SELECT b.blocker_task_id
             FROM planning_task_blockers b
             JOIN chain ON b.task_id = chain.id
         )
         SELECT EXISTS(SELECT 1 FROM chain WHERE id = ?2)",
        params![blocker_task_id, task_id],
        |row| row.get(0),
    )?;
    if creates_cycle {
        bail!("Task dependency cycle detected");
    }

    let transaction = NestableTx::begin(conn)?;
    transaction.execute(
        "INSERT OR IGNORE INTO planning_task_blockers
         (task_id, blocker_task_id, created_at) VALUES (?1, ?2, ?3)",
        params![task_id, blocker_task_id, Utc::now().to_rfc3339(),],
    )?;
    insert_event(
        &transaction,
        task_id,
        "blocker_added",
        &request.actor,
        serde_json::json!({"blocker_task_id": blocker_task_id}),
    )?;
    transaction.commit()?;
    get_task(conn, task_id)?.context("Planning task disappeared")
}

/// Remove one explicit dependency edge without changing either task's status.
///
/// The operation is intentionally idempotent: MCP clients can safely retry a
/// request after losing the HTTP response. We only append an audit event when
/// a relation was actually removed, so retries do not invent history.
pub fn remove_blocker(
    conn: &Connection,
    task_reference: &str,
    blocker_reference: &str,
    actor: &PlanningActor,
) -> Result<PlanningTaskDetail> {
    let task_id = resolve_task_id(conn, task_reference)?;
    let blocker_task_id = resolve_task_id(conn, blocker_reference)?;
    validate_actor(actor)?;

    let transaction = NestableTx::begin(conn)?;
    let removed = transaction.execute(
        "DELETE FROM planning_task_blockers
         WHERE task_id = ?1 AND blocker_task_id = ?2",
        params![task_id, blocker_task_id],
    )?;
    if removed > 0 {
        insert_event(
            &transaction,
            &task_id,
            "blocker_removed",
            actor,
            serde_json::json!({"blocker_task_id": blocker_task_id}),
        )?;
    }
    transaction.commit()?;
    get_task(conn, &task_id)?.context("Planning task disappeared")
}

pub fn task_changes(
    conn: &Connection,
    discussion_id: &str,
    since: Option<&str>,
) -> Result<Vec<PlanningTaskChange>> {
    let discussion_exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM discussions WHERE id = ?1)",
        [discussion_id],
        |row| row.get(0),
    )?;
    if !discussion_exists {
        bail!("Discussion not found");
    }
    let since = since.unwrap_or("1970-01-01T00:00:00Z");
    DateTime::parse_from_rfc3339(since).context("since must be an RFC 3339 timestamp")?;
    let mut statement = conn.prepare(
        "SELECT e.id, e.task_id, t.task_number, t.title, e.action, e.actor_kind,
                e.actor_id, e.actor_session_id, e.changes_json, e.source_message_id, e.created_at
         FROM planning_task_events e
         JOIN planning_tasks t ON t.id = e.task_id
         JOIN planning_task_discussions d ON d.task_id = e.task_id
         WHERE d.discussion_id = ?1
           AND unixepoch(e.created_at, 'subsec') > unixepoch(?2, 'subsec')
         ORDER BY e.created_at, e.rowid
         LIMIT 200",
    )?;
    let rows = statement.query_map(params![discussion_id, since], |row| {
        let task_number: i64 = row.get(2)?;
        let actor_kind: String = row.get(5)?;
        let changes: String = row.get(8)?;
        Ok(PlanningTaskChange {
            task_id: row.get(1)?,
            task_reference: format!("KT-{task_number}"),
            task_title: row.get(3)?,
            event: PlanningTaskEvent {
                id: row.get(0)?,
                action: row.get(4)?,
                actor_kind: actor_kind.parse().unwrap_or(PlanningActorKind::Human),
                actor_id: row.get(6)?,
                actor_session_id: row.get(7)?,
                changes: serde_json::from_str(&changes).unwrap_or(serde_json::Value::Null),
                source_message_id: row.get(9)?,
                created_at: parse_dt(row.get(10)?),
            },
        })
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}

pub fn change_count_since_last_agent(conn: &Connection, discussion_id: &str) -> Result<u32> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*)
         FROM planning_task_events e
         JOIN planning_task_discussions d ON d.task_id = e.task_id
         WHERE d.discussion_id = ?1
           AND unixepoch(e.created_at, 'subsec') > COALESCE(
             (SELECT MAX(unixepoch(timestamp, 'subsec')) FROM messages
              WHERE discussion_id = ?1 AND role = 'Agent'),
             unixepoch('1970-01-01T00:00:00Z', 'subsec')
           )",
        [discussion_id],
        |row| row.get(0),
    )?;
    Ok(count as u32)
}

pub fn get_discussion_plan(conn: &Connection, discussion_id: &str) -> Result<DiscussionPlan> {
    let discussion_exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM discussions WHERE id = ?1)",
        [discussion_id],
        |row| row.get(0),
    )?;
    if !discussion_exists {
        bail!("Discussion not found");
    }

    let mut statement = conn.prepare(
        "SELECT relation.task_id, relation.placement, relation.is_primary, relation.position
         FROM planning_task_discussions relation
         JOIN planning_tasks task ON task.id = relation.task_id
         WHERE relation.discussion_id = ?1
           AND task.status <> 'archived'
         ORDER BY relation.placement = 'later', relation.position, relation.created_at,
                  task.task_number",
    )?;
    let rows = statement
        .query_map([discussion_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    // KT-30 — batch the projection instead of per-relation `get_summary`
    // (which fired 4 queries per task → ~4N+1). Both loads run a FIXED number
    // of query families regardless of the number of relations.
    let summaries = load_summaries_for_discussion(conn, discussion_id)?;
    let mut dependencies = load_active_dependencies_for_discussion(conn, discussion_id)?;

    let mut primary_objective = None;
    let mut active = Vec::new();
    let mut later = Vec::new();
    let mut stats = PlanningPlanStats::default();
    for (task_id, placement, is_primary, position) in rows {
        let Some(task) = summaries.get(&task_id).cloned() else {
            continue;
        };
        if is_primary {
            primary_objective = Some(task.clone());
        }
        let placement = PlanningPlacement::from_str(&placement)?;
        let active_blockers = dependencies.remove(&task_id).unwrap_or_default();
        let is_active = placement == PlanningPlacement::Active;
        // Active-only bucket, strict precedence done > blocked > awaiting_merge >
        // in_progress > ideas > ready. `blocked` = an explicit Blocked status OR any active
        // blocker (`blocker_count` already counts only non done/archived
        // blockers). A nascent `Idea` has its own bucket so `ready` stays equal
        // to the actionable count. `ready` is the residual = Todo, no active
        // blocker. See PlanningPlanStats.
        let has_active_blocker = task.blocker_count > 0;
        if is_active {
            match task.status {
                PlanningTaskStatus::Done => stats.done += 1,
                PlanningTaskStatus::Blocked => stats.blocked += 1,
                _ if has_active_blocker => stats.blocked += 1,
                PlanningTaskStatus::InProgress if task.awaiting_merge.is_some() => {
                    stats.awaiting_merge += 1
                }
                PlanningTaskStatus::InProgress => stats.in_progress += 1,
                PlanningTaskStatus::Idea => stats.ideas += 1,
                _ => stats.ready += 1,
            }
        } else {
            stats.later += 1;
        }
        // Actionable: strictly a Todo with no active blocker, and only on the
        // Active side. A Later relation, an Idea, or anything started/blocked is
        // never actionable.
        let actionable =
            is_active && task.status == PlanningTaskStatus::Todo && !has_active_blocker;
        let relation = PlanningDiscussionRelation {
            placement,
            is_primary,
            position,
            task,
            active_blockers,
            actionable,
        };
        if is_active {
            active.push(relation);
        } else {
            later.push(relation);
        }
    }
    Ok(DiscussionPlan {
        discussion_id: discussion_id.to_string(),
        primary_objective,
        // Retained aliases: total = the five Active buckets, completed = done.
        total_active: active.len() as u32,
        completed_active: stats.done,
        active,
        later,
        stats,
    })
}

/// KT-30 — load every linked task's [`PlanningTaskSummary`] for a discussion in
/// a FIXED number of queries (main aggregate + projects + discussions + tags),
/// grouping the multi-valued columns in Rust. Filters through
/// `planning_task_discussions` by `discussion_id` so there is no per-task query
/// and no unbounded `IN (…)` parameter list.
fn load_summaries_for_discussion(
    conn: &Connection,
    discussion_id: &str,
) -> Result<std::collections::HashMap<String, PlanningTaskSummary>> {
    let projects = load_grouped_by_task(
        conn,
        "SELECT ptd.task_id, ptp.project_id
           FROM planning_task_discussions ptd
           JOIN planning_task_projects ptp ON ptp.task_id = ptd.task_id
          WHERE ptd.discussion_id = ?1
         UNION
         SELECT ptd.task_id, d.project_id
           FROM planning_task_discussions ptd
           JOIN planning_task_discussions link ON link.task_id = ptd.task_id
           JOIN discussions d ON d.id = link.discussion_id
          WHERE ptd.discussion_id = ?1 AND d.project_id IS NOT NULL
          ORDER BY 1, 2",
        discussion_id,
    )?;
    let discussions = load_grouped_by_task(
        conn,
        "SELECT ptd.task_id, link.discussion_id
           FROM planning_task_discussions ptd
           JOIN planning_task_discussions link ON link.task_id = ptd.task_id
          WHERE ptd.discussion_id = ?1
          ORDER BY 1, 2",
        discussion_id,
    )?;
    let tags = load_grouped_by_task(
        conn,
        "SELECT ptd.task_id, tg.tag
           FROM planning_task_discussions ptd
           JOIN planning_task_tags tg ON tg.task_id = ptd.task_id
          WHERE ptd.discussion_id = ?1
          ORDER BY ptd.task_id, tg.tag COLLATE NOCASE",
        discussion_id,
    )?;

    let mut assignees = load_assignees(conn, AssigneeScope::Discussion(discussion_id))?;
    let mut live_checks = load_live_checks(
        conn,
        "t.id IN (SELECT task_id FROM planning_task_discussions WHERE discussion_id = ?1)",
        discussion_id,
    )?;
    let mut awaiting_merge = load_awaiting_merge(
        conn,
        "t.id IN (SELECT task_id FROM planning_task_discussions WHERE discussion_id = ?1)",
        discussion_id,
    )?;

    let mut stmt = conn.prepare(
        "SELECT t.id, t.task_number, t.parent_id, p.task_number, p.title,
                t.title, t.status, t.priority, t.rank, t.created_at, t.updated_at,
                COUNT(c.id),
                COALESCE(SUM(CASE WHEN c.status = 'done' THEN 1 ELSE 0 END), 0),
                (SELECT COUNT(*)
                 FROM planning_task_blockers b
                 JOIN planning_tasks blocker ON blocker.id = b.blocker_task_id
                 WHERE b.task_id = t.id
                   AND blocker.status NOT IN ('done', 'archived')
            AND NOT (blocker.status = 'in_progress'
                       AND blocker.awaiting_merge_branch IS NOT NULL)),
                t.pinned
         FROM planning_task_discussions ptd
         JOIN planning_tasks t ON t.id = ptd.task_id
         LEFT JOIN planning_tasks p ON p.id = t.parent_id
         LEFT JOIN planning_tasks c ON c.parent_id = t.id
         WHERE ptd.discussion_id = ?1
         GROUP BY t.id",
    )?;
    // Collect raw rows first, then parse the enums OUTSIDE the rusqlite closure
    // so a corrupt status/priority propagates an error (`?`) instead of silently
    // defaulting — matching the old per-task `get_summary`.
    type RawSummary = (
        String,         // id
        i64,            // task_number
        Option<String>, // parent_id
        Option<i64>,    // parent_task_number
        Option<String>, // parent_title
        String,         // title
        String,         // status
        String,         // priority
        i64,            // rank
        String,         // created_at
        String,         // updated_at
        i64,            // total_subtasks
        i64,            // completed_subtasks
        i64,            // blocker_count
        bool,           // pinned
    );
    let raw_rows: Vec<RawSummary> = stmt
        .query_map([discussion_id], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
                row.get(11)?,
                row.get(12)?,
                row.get(13)?,
                row.get(14)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;

    let mut summaries = std::collections::HashMap::new();
    for raw in raw_rows {
        let (
            id,
            task_number,
            parent_id,
            parent_task_number,
            parent_title,
            title,
            status,
            priority,
            rank,
            created_at,
            updated_at,
            total_subtasks,
            completed_subtasks,
            blocker_count,
            pinned,
        ) = raw;
        let summary = PlanningTaskSummary {
            assignees: assignees.remove(&id).unwrap_or_default(),
            live_checks: live_checks.remove(&id).unwrap_or_default(),
            awaiting_merge: awaiting_merge.remove(&id),
            project_ids: projects.get(&id).cloned().unwrap_or_default(),
            discussion_ids: discussions.get(&id).cloned().unwrap_or_default(),
            tags: tags.get(&id).cloned().unwrap_or_default(),
            reference: format!("KT-{task_number}"),
            parent_id,
            parent_reference: parent_task_number.map(|n| format!("KT-{n}")),
            parent_title,
            title,
            status: PlanningTaskStatus::from_str(&status)?,
            priority: PlanningTaskPriority::from_str(&priority)?,
            rank,
            completed_subtasks: completed_subtasks as u32,
            total_subtasks: total_subtasks as u32,
            blocker_count: blocker_count as u32,
            pinned,
            created_at: parse_dt(created_at),
            updated_at: parse_dt(updated_at),
            id,
        };
        summaries.insert(summary.id.clone(), summary);
    }
    Ok(summaries)
}

/// KT-30 — load every linked task's ACTIVE blockers (status not done/archived)
/// as minimal, non-recursive [`PlanningDependencySummary`] rows, grouped by the
/// blocked task. Three fixed queries: the blocker cores, then the blockers'
/// projects and discussions (grouped in Rust) — never one query per task.
fn load_active_dependencies_for_discussion(
    conn: &Connection,
    discussion_id: &str,
) -> Result<std::collections::HashMap<String, Vec<PlanningDependencySummary>>> {
    // (blocked_task_id, blocker_id, blocker_number, title, status), plan order.
    let mut stmt = conn.prepare(
        "SELECT ptd.task_id, blocker.id, blocker.task_number, blocker.title, blocker.status
           FROM planning_task_discussions ptd
           JOIN planning_task_blockers b ON b.task_id = ptd.task_id
           JOIN planning_tasks blocker ON blocker.id = b.blocker_task_id
          WHERE ptd.discussion_id = ?1
            AND blocker.status NOT IN ('done', 'archived')
            AND NOT (blocker.status = 'in_progress'
                       AND blocker.awaiting_merge_branch IS NOT NULL)
          ORDER BY ptd.task_id, blocker.task_number",
    )?;
    let rows = stmt
        .query_map([discussion_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    if rows.is_empty() {
        return Ok(std::collections::HashMap::new());
    }

    // The blockers' own project/discussion ids, batched over the distinct
    // blocker set (one query each; the blocker's own blockers are NOT expanded).
    let blocker_ids: Vec<Value> = {
        let mut seen = std::collections::HashSet::new();
        rows.iter()
            .filter(|(_, blocker_id, ..)| seen.insert(blocker_id.clone()))
            .map(|(_, blocker_id, ..)| Value::Text(blocker_id.clone()))
            .collect()
    };
    let placeholders = vec!["?"; blocker_ids.len()].join(",");
    // The UNION references the id set in BOTH arms, so bind it twice, in order.
    let blocker_ids_twice: Vec<Value> = blocker_ids
        .iter()
        .cloned()
        .chain(blocker_ids.iter().cloned())
        .collect();
    let blocker_projects = load_grouped_by_task(
        conn,
        &format!(
            "SELECT task_id, project_id
               FROM planning_task_projects WHERE task_id IN ({placeholders})
             UNION
             SELECT link.task_id, d.project_id
               FROM planning_task_discussions link
               JOIN discussions d ON d.id = link.discussion_id
              WHERE link.task_id IN ({placeholders}) AND d.project_id IS NOT NULL
              ORDER BY 1, 2"
        ),
        BindTasks::Ids(&blocker_ids_twice),
    )?;
    let blocker_discussions = load_grouped_by_task(
        conn,
        &format!(
            "SELECT task_id, discussion_id FROM planning_task_discussions
              WHERE task_id IN ({placeholders}) ORDER BY task_id, discussion_id"
        ),
        BindTasks::Ids(&blocker_ids),
    )?;

    let mut by_task: std::collections::HashMap<String, Vec<PlanningDependencySummary>> =
        std::collections::HashMap::new();
    for (blocked_id, blocker_id, blocker_number, title, status) in rows {
        by_task
            .entry(blocked_id)
            .or_default()
            .push(PlanningDependencySummary {
                project_ids: blocker_projects
                    .get(&blocker_id)
                    .cloned()
                    .unwrap_or_default(),
                discussion_ids: blocker_discussions
                    .get(&blocker_id)
                    .cloned()
                    .unwrap_or_default(),
                reference: format!("KT-{blocker_number}"),
                title,
                status: PlanningTaskStatus::from_str(&status)?,
                id: blocker_id,
            });
    }
    Ok(by_task)
}

/// Binding strategy for [`load_grouped_by_task`]: either a single discussion id
/// (the query filters through `planning_task_discussions`) or an explicit list
/// of task ids bound to an `IN (…)` placeholder set the caller already built.
enum BindTasks<'a> {
    Discussion(&'a str),
    Ids(&'a [Value]),
}

impl<'a> From<&'a str> for BindTasks<'a> {
    fn from(discussion_id: &'a str) -> Self {
        BindTasks::Discussion(discussion_id)
    }
}

/// Run a `(task_id, value)` query and group the values per task, preserving the
/// query's row order within each task. One statement, whatever the row count.
fn load_grouped_by_task<'a>(
    conn: &Connection,
    sql: &str,
    bind: impl Into<BindTasks<'a>>,
) -> Result<std::collections::HashMap<String, Vec<String>>> {
    let mut stmt = conn.prepare(sql)?;
    let map_row = |row: &rusqlite::Row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?));
    let pairs: Vec<(String, String)> = match bind.into() {
        BindTasks::Discussion(id) => stmt
            .query_map([id], map_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
        BindTasks::Ids(ids) => stmt
            .query_map(params_from_iter(ids.iter()), map_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?,
    };
    let mut grouped: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for (task_id, value) in pairs {
        grouped.entry(task_id).or_default().push(value);
    }
    Ok(grouped)
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "planning_assignees_tests.rs"]
mod assignees_tests;

#[cfg(all(test, feature = "full-tests"))]
#[path = "planning_archive_tests.rs"]
mod archive_tests;

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::db::migrations;

    fn connection() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        migrations::run(&connection).unwrap();
        connection
    }

    fn request(title: &str) -> CreatePlanningTaskRequest {
        CreatePlanningTaskRequest {
            title: title.into(),
            discussion_id: None,
            idempotency_key: None,
            description: String::new(),
            status: PlanningTaskStatus::Todo,
            priority: PlanningTaskPriority::Normal,
            parent_id: None,
            project_ids: Vec::new(),
            tags: Vec::new(),
            definition_of_done: Vec::new(),
            links: Vec::new(),
            actor: PlanningActor::default(),
        }
    }

    #[test]
    fn idempotency_prefix_lookup_is_literal_and_read_only() {
        let conn = connection();
        for key in [
            "audit:p_1:TD-1",
            "audit:p_1:TD-2",
            "audit:pX1:TD-3",
            "audit:p_10:TD-4",
        ] {
            create_task(
                &conn,
                &CreatePlanningTaskRequest {
                    idempotency_key: Some(key.into()),
                    ..request(key)
                },
            )
            .unwrap();
        }
        let count = |conn: &Connection| -> i64 {
            conn.query_row("SELECT COUNT(*) FROM planning_tasks", [], |r| r.get(0))
                .unwrap()
        };
        let before = count(&conn);
        let found = tasks_by_idempotency_prefix(&conn, "audit:p_1:").unwrap();
        let keys: Vec<&str> = found.iter().map(|(k, _, _)| k.as_str()).collect();
        assert_eq!(keys, ["audit:p_1:TD-1", "audit:p_1:TD-2"]);
        assert!(found.iter().all(|(_, _, r)| r.starts_with("KT-")));
        assert_eq!(count(&conn), before);
        assert!(tasks_by_idempotency_prefix(&conn, "audit:none:")
            .unwrap()
            .is_empty());
        assert!(tasks_by_idempotency_prefix(&conn, "").is_err());
    }

    /// KT-799 — two writers that both read the task before writing: each one's
    /// tag stays, and a removal touches its own tag only.
    #[test]
    fn tags_added_by_two_writers_are_both_kept() {
        let conn = connection();
        let mut create = request("Tagged");
        create.tags = vec!["bug".into(), "phase:plan".into()];
        let id = create_task(&conn, &create).unwrap().summary.id;
        let edit = |add: &[&str], remove: &[&str]| {
            let list = |tags: &[&str]| {
                (!tags.is_empty()).then(|| tags.iter().map(|t| t.to_string()).collect())
            };
            UpdatePlanningTaskRequest {
                add_tags: list(add),
                remove_tags: list(remove),
                ..update_request()
            }
        };
        let phase = edit(&["phase:code"], &["phase:plan"]);
        let agent = edit(&["needs-review", "BUG"], &[]);
        update_task(&conn, &id, &phase).unwrap();
        let mut tags = update_task(&conn, &id, &agent).unwrap().summary.tags;
        tags.sort();
        assert_eq!(tags, ["bug", "needs-review", "phase:code"]);
        let changes: String = conn
            .query_row(
                "SELECT changes_json FROM planning_task_events
                  WHERE task_id = ?1 ORDER BY rowid DESC LIMIT 1",
                [&id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(changes.contains("needs-review"), "{changes}");

        let mut mixed = edit(&["x"], &[]);
        mixed.tags = Some(vec![]);
        assert!(update_task(&conn, &id, &mixed).is_err());
        assert!(update_task(&conn, &id, &edit(&["x"], &["X"])).is_err());
        let kept = get_task(&conn, &id).unwrap().unwrap().summary.tags;
        assert_eq!(kept.len(), 3, "a refused edit changes nothing");
    }

    fn update_request() -> UpdatePlanningTaskRequest {
        UpdatePlanningTaskRequest {
            pinned: None,
            title: None,
            description: None,
            status: None,
            priority: None,
            parent_id: None,
            blocked_reason: None,
            rank: None,
            project_ids: None,
            tags: None,
            add_tags: None,
            remove_tags: None,
            add_definition_of_done: None,
            definition_of_done: None,
            links: None,
            actor: PlanningActor::default(),
        }
    }

    #[test]
    fn creates_stable_references_and_compact_summaries() {
        let connection = connection();
        let mut first_request = request("First");
        first_request.tags = vec!["platform".into()];
        let first = create_task(&connection, &first_request).unwrap();
        let second = create_task(&connection, &request("Second")).unwrap();
        assert_eq!(first.summary.reference, "KT-1");
        assert_eq!(second.summary.reference, "KT-2");

        let listed = list_tasks(&connection, &PlanningTaskListQuery::default()).unwrap();
        assert_eq!(listed.items.len(), 2);
        assert_eq!(listed.items[0].title, "First");
        assert!(listed.items[0].discussion_ids.is_empty());

        let tagged = list_tasks(
            &connection,
            &PlanningTaskListQuery {
                tag: Some("PLATFORM".into()),
                ..PlanningTaskListQuery::default()
            },
        )
        .unwrap();
        assert_eq!(tagged.items.len(), 1);
        assert_eq!(tagged.items[0].id, first.summary.id);
    }

    #[test]
    fn planning_dod_rejection_names_the_first_invalid_item_without_its_text() {
        let mut task = request("Check");
        task.definition_of_done = ["OK", "private".repeat(72).as_str(), ""]
            .into_iter()
            .map(|sentence| CreatePlanningDodItem {
                id: None,
                sentence: sentence.to_owned(),
                completed: false,
                verification: None,
            })
            .collect();
        let error = validate_dod(&task.definition_of_done).unwrap_err();
        assert!(matches!(
            error.downcast_ref::<InvalidDod>(),
            Some(InvalidDod::Sentence {
                item: 2,
                length: 504
            })
        ));
        assert!(!error.to_string().contains("private"));
    }

    #[test]
    fn planning_events_distinguish_sessions_of_the_same_provider() {
        let connection = connection();
        let mut first = request("First session");
        first.actor = PlanningActor {
            kind: PlanningActorKind::Agent,
            id: Some("ClaudeCode".into()),
            session_id: Some("session-a".into()),
            source_message_id: None,
            token_declared: false,
        };
        let mut second = request("Second session");
        second.actor = PlanningActor {
            kind: PlanningActorKind::Agent,
            id: Some("ClaudeCode".into()),
            session_id: Some("session-b".into()),
            source_message_id: None,
            token_declared: false,
        };

        let first = create_task(&connection, &first).unwrap();
        let second = create_task(&connection, &second).unwrap();
        assert_eq!(first.events[0].actor_id.as_deref(), Some("ClaudeCode"));
        assert_eq!(second.events[0].actor_id.as_deref(), Some("ClaudeCode"));
        assert_eq!(
            first.events[0].actor_session_id.as_deref(),
            Some("session-a")
        );
        assert_eq!(
            second.events[0].actor_session_id.as_deref(),
            Some("session-b")
        );
    }

    #[test]
    fn create_fingerprint_stays_compatible_when_discussion_target_is_absent() {
        let create = request("Legacy retry");
        let fingerprint = create_request_fingerprint(&create, None, &[], None).unwrap();
        let legacy_canonical = serde_json::to_vec(&serde_json::json!({
            "title": "Legacy retry",
            "description": "",
            "status": PlanningTaskStatus::Todo,
            "priority": PlanningTaskPriority::Normal,
            "parent_id": serde_json::Value::Null,
            "project_ids": Vec::<String>::new(),
            "tags": Vec::<String>::new(),
            "definition_of_done": Vec::<serde_json::Value>::new(),
            "links": Vec::<serde_json::Value>::new(),
        }))
        .unwrap();
        let legacy_digest: String = Sha256::digest(legacy_canonical)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();

        assert_eq!(fingerprint, format!("v1:{legacy_digest}"));
        assert_ne!(
            fingerprint,
            create_request_fingerprint(&create, None, &[], Some("disc-target")).unwrap()
        );
    }

    #[test]
    fn create_task_can_atomically_link_an_existing_discussion() {
        let connection = connection();
        seed_disc(&connection, "disc-target");
        let mut create = request("Plan in target");
        create.discussion_id = Some(" disc-target ".into());

        let task = create_task(&connection, &create).unwrap();

        assert_eq!(task.summary.discussion_ids, vec!["disc-target"]);
        let plan = get_discussion_plan(&connection, "disc-target").unwrap();
        assert_eq!(plan.active.len(), 1);
        assert_eq!(plan.active[0].task.id, task.summary.id);
        assert!(task
            .events
            .iter()
            .any(|event| event.action == "discussion_linked"));
    }

    #[test]
    fn create_task_rejects_an_unknown_discussion_without_leaving_an_orphan() {
        let connection = connection();
        let mut create = request("Must not survive");
        create.discussion_id = Some("missing-discussion".into());

        let error = create_task(&connection, &create).unwrap_err();

        assert!(error.to_string().contains("Discussion not found"));
        let count: i64 = connection
            .query_row("SELECT COUNT(*) FROM planning_tasks", [], |row| row.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }

    #[test]
    fn task_detail_exposes_linked_discussion_workspaces() {
        let connection = connection();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('p-workspace', 'Workspace', '/repo', ?1, ?1)",
                [&now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO discussions (
                     id, project_id, title, created_at, updated_at
                 ) VALUES ('d-workspace', 'p-workspace', 'Room', ?1, ?1)",
                [&now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO discussion_sessions (
                     id, disc_id, agent_type, session_id, role, status, joined_at
                 ) VALUES (
                     41, 'd-workspace', 'Codex', 'sess-workspace',
                     'peer', 'active', ?1
                 )",
                [&now],
            )
            .unwrap();
        let mut create = request("Workspace-aware task");
        create.project_ids = vec!["p-workspace".into()];
        let task = create_task(&connection, &create).unwrap();
        crate::db::discussion_workspaces::upsert_external(
            &connection,
            "d-workspace",
            41,
            Some(&task.summary.id),
            "p-workspace",
            "/repo-worktree",
            "/repo-worktree",
            "feature/workspace",
            "abc123",
        )
        .unwrap();

        let detail = get_task(&connection, &task.summary.reference)
            .unwrap()
            .unwrap();
        assert_eq!(detail.workspaces.len(), 1);
        assert_eq!(detail.workspaces[0].disc_id, "d-workspace");
        assert_eq!(
            detail.workspaces[0].session_agent_type.as_deref(),
            Some("Codex")
        );
    }

    #[test]
    fn rejects_parent_and_blocker_cycles() {
        let connection = connection();
        let first = create_task(&connection, &request("First")).unwrap();
        let mut child_request = request("Child");
        child_request.parent_id = Some(first.summary.reference.clone());
        let child = create_task(&connection, &child_request).unwrap();
        let parent = get_task(&connection, &first.summary.id).unwrap().unwrap();
        assert_eq!(parent.subtasks.len(), 1);
        assert_eq!(parent.subtasks[0].id, child.summary.id);
        assert_eq!(
            child.summary.parent_reference.as_deref(),
            Some(first.summary.reference.as_str())
        );

        let update = UpdatePlanningTaskRequest {
            pinned: None,
            title: None,
            description: None,
            status: None,
            priority: None,
            parent_id: Some(Some(child.summary.id.clone())),
            blocked_reason: None,
            rank: None,
            project_ids: None,
            tags: None,
            add_tags: None,
            remove_tags: None,
            add_definition_of_done: None,
            definition_of_done: None,
            links: None,
            actor: PlanningActor::default(),
        };
        assert!(update_task(&connection, &first.summary.id, &update)
            .unwrap_err()
            .to_string()
            .contains("cycle"));

        add_blocker(
            &connection,
            &child.summary.id,
            &AddPlanningBlockerRequest {
                blocker_task_id: first.summary.id.clone(),
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        assert!(add_blocker(
            &connection,
            &first.summary.id,
            &AddPlanningBlockerRequest {
                blocker_task_id: child.summary.id,
                actor: PlanningActor::default(),
            },
        )
        .unwrap_err()
        .to_string()
        .contains("cycle"));
    }

    #[test]
    fn blocker_removal_accepts_references_and_is_idempotent() {
        let connection = connection();
        let task = create_task(&connection, &request("Blocked task")).unwrap();
        let blocker = create_task(&connection, &request("Dependency")).unwrap();
        let actor = PlanningActor {
            kind: PlanningActorKind::Agent,
            id: Some("Codex".into()),
            session_id: None,
            source_message_id: None,
            token_declared: false,
        };
        add_blocker(
            &connection,
            &task.summary.reference,
            &AddPlanningBlockerRequest {
                blocker_task_id: blocker.summary.reference.clone(),
                actor: actor.clone(),
            },
        )
        .unwrap();

        let removed = remove_blocker(
            &connection,
            &task.summary.reference,
            &blocker.summary.reference,
            &actor,
        )
        .unwrap();
        assert!(removed.blockers.is_empty());
        assert_eq!(removed.summary.blocker_count, 0);
        assert_eq!(removed.events[0].action, "blocker_removed");
        assert_eq!(removed.events[0].actor_id.as_deref(), Some("Codex"));

        let retried =
            remove_blocker(&connection, &task.summary.id, &blocker.summary.id, &actor).unwrap();
        assert_eq!(retried.events.len(), removed.events.len());
        assert_eq!(retried.events[0].action, "blocker_removed");
    }

    #[test]
    fn discussion_has_only_one_primary_objective() {
        let connection = connection();
        connection
            .execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('disc-1', 'Plan', ?1, ?1)",
                [Utc::now().to_rfc3339()],
            )
            .unwrap();
        let first = create_task(&connection, &request("First")).unwrap();
        let second = create_task(&connection, &request("Second")).unwrap();
        for task_id in [&first.summary.id, &second.summary.id] {
            link_discussion(
                &connection,
                task_id,
                &LinkPlanningDiscussionRequest {
                    discussion_id: "disc-1".into(),
                    placement: PlanningPlacement::Active,
                    is_primary: true,
                    position: None,
                    actor: PlanningActor::default(),
                },
            )
            .unwrap();
        }
        let plan = get_discussion_plan(&connection, "disc-1").unwrap();
        assert_eq!(plan.primary_objective.unwrap().title, "Second");
        assert_eq!(
            plan.active
                .iter()
                .filter(|relation| relation.is_primary)
                .count(),
            1
        );
        assert_eq!(
            change_count_since_last_agent(&connection, "disc-1").unwrap(),
            4
        );

        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order)
                 VALUES ('agent-plan', 'disc-1', 'Agent', 'ack', ?1, 1)",
                [(Utc::now() + chrono::Duration::seconds(1)).to_rfc3339()],
            )
            .unwrap();
        assert_eq!(
            change_count_since_last_agent(&connection, "disc-1").unwrap(),
            0
        );
    }

    #[test]
    fn discussion_plan_excludes_archived_tasks() {
        let connection = connection();
        connection
            .execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('disc-archived-plan', 'Plan', ?1, ?1)",
                [Utc::now().to_rfc3339()],
            )
            .unwrap();
        let task = create_task(&connection, &request("Archived")).unwrap();
        link_discussion(
            &connection,
            &task.summary.id,
            &LinkPlanningDiscussionRequest {
                discussion_id: "disc-archived-plan".into(),
                placement: PlanningPlacement::Later,
                is_primary: false,
                position: None,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        update_task(
            &connection,
            &task.summary.id,
            &UpdatePlanningTaskRequest {
                pinned: None,
                title: None,
                description: None,
                status: Some(PlanningTaskStatus::Archived),
                priority: None,
                parent_id: None,
                blocked_reason: None,
                rank: None,
                project_ids: None,
                tags: None,
                add_tags: None,
                remove_tags: None,
                add_definition_of_done: None,
                definition_of_done: None,
                links: None,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();

        let plan = get_discussion_plan(&connection, "disc-archived-plan").unwrap();
        assert!(plan.active.is_empty());
        assert!(plan.later.is_empty());
    }

    #[test]
    fn discussion_tasks_inherit_the_discussion_project_for_filters_and_badges() {
        let connection = connection();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('project-1', 'Project', '/tmp/project-1', ?1, ?1)",
                [&now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO discussions
                 (id, project_id, title, created_at, updated_at)
                 VALUES ('disc-project', 'project-1', 'Plan', ?1, ?1)",
                [&now],
            )
            .unwrap();
        let task = create_task(&connection, &request("Inherited project")).unwrap();
        link_discussion(
            &connection,
            &task.summary.id,
            &LinkPlanningDiscussionRequest {
                discussion_id: "disc-project".into(),
                placement: PlanningPlacement::Active,
                is_primary: false,
                position: None,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();

        let detail = get_task(&connection, &task.summary.id).unwrap().unwrap();
        assert_eq!(detail.summary.project_ids, vec!["project-1".to_string()]);

        let project_tasks = list_tasks(
            &connection,
            &PlanningTaskListQuery {
                project_id: Some("project-1".into()),
                ..PlanningTaskListQuery::default()
            },
        )
        .unwrap();
        assert_eq!(project_tasks.items.len(), 1);
        assert_eq!(project_tasks.items[0].id, task.summary.id);
        assert_eq!(
            project_tasks.items[0].project_ids,
            vec!["project-1".to_string()]
        );
    }

    /// KT-1351 — the project tab, the Planning page and `task_list` all read
    /// `total`. On a project mixing subtasks, a multi-project task, a task
    /// reached only through a discussion, a done task and an archived one, it
    /// is the same number whatever the page size, and it counts exactly the
    /// non-archived tasks the pages return.
    #[test]
    fn project_task_total_is_one_definition_across_pages() {
        let connection = connection();
        let now = Utc::now().to_rfc3339();
        for id in ["p-a", "p-b"] {
            connection
                .execute(
                    "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES (?1, ?1, ?2, ?3, ?3)",
                    params![id, format!("/tmp/{id}"), now],
                )
                .unwrap();
        }
        connection
            .execute(
                "INSERT INTO discussions (id, project_id, title, created_at, updated_at)
                 VALUES ('disc-a', 'p-a', 'Plan', ?1, ?1)",
                [&now],
            )
            .unwrap();
        let in_project = |title: &str, projects: &[&str]| CreatePlanningTaskRequest {
            project_ids: projects.iter().map(|id| id.to_string()).collect(),
            ..request(title)
        };

        let parent = create_task(&connection, &in_project("Parent", &["p-a"])).unwrap();
        let subtask = CreatePlanningTaskRequest {
            parent_id: Some(parent.summary.reference.clone()),
            ..in_project("Subtask", &["p-a"])
        };
        create_task(&connection, &subtask).unwrap();
        create_task(&connection, &in_project("Shared", &["p-a", "p-b"])).unwrap();
        create_task(&connection, &in_project("Only B", &["p-b"])).unwrap();
        let done = create_task(&connection, &in_project("Done", &["p-a"])).unwrap();
        let archived = create_task(&connection, &in_project("Archived", &["p-a"])).unwrap();
        for (id, status) in [
            (&done.summary.id, PlanningTaskStatus::Done),
            (&archived.summary.id, PlanningTaskStatus::Archived),
        ] {
            update_task(
                &connection,
                id,
                &UpdatePlanningTaskRequest {
                    status: Some(status),
                    ..update_request()
                },
            )
            .unwrap();
        }
        let via_discussion = create_task(&connection, &request("Via discussion")).unwrap();
        link_discussion(
            &connection,
            &via_discussion.summary.id,
            &LinkPlanningDiscussionRequest {
                discussion_id: "disc-a".into(),
                placement: PlanningPlacement::Active,
                is_primary: false,
                position: None,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();

        let query = |limit: u32, cursor: Option<i64>| PlanningTaskListQuery {
            project_id: Some("p-a".into()),
            limit,
            cursor,
            ..PlanningTaskListQuery::default()
        };
        // Parent, Subtask, Shared, Done, Via discussion — Archived and Only B
        // are out.
        let whole = list_tasks(&connection, &query(100, None)).unwrap();
        assert_eq!(whole.items.len(), 5);
        assert_eq!(whole.total, 5);

        let first = list_tasks(&connection, &query(2, None)).unwrap();
        assert_eq!(first.items.len(), 2);
        assert_eq!(first.total, 5, "total is not the size of the page");
        let last = list_tasks(&connection, &query(2, Some(4))).unwrap();
        assert_eq!(last.items.len(), 1);
        assert_eq!(last.total, 5);

        let archived_only = list_tasks(
            &connection,
            &PlanningTaskListQuery {
                status: Some(PlanningTaskStatus::Archived),
                ..query(100, None)
            },
        )
        .unwrap();
        assert_eq!(
            (archived_only.items.len() as i64, archived_only.total),
            (1, 1)
        );

        let other = list_tasks(
            &connection,
            &PlanningTaskListQuery {
                project_id: Some("p-b".into()),
                ..PlanningTaskListQuery::default()
            },
        )
        .unwrap();
        assert_eq!(
            other.total, 2,
            "a multi-project task counts in each project"
        );

        // The sidebar's group counts come from the same set, at any page size:
        // `project_totals` agrees with what a per-project query reports. They are
        // computed once, on the first page.
        for page in [query(100, None), query(2, None), query(2, Some(0))] {
            let listed = list_tasks(&connection, &page).unwrap();
            let totals = listed.project_totals.as_ref().expect("first page counts");
            assert_eq!(totals.get("p-a"), Some(&5));
            // Shared is the only p-a task also in p-b.
            assert_eq!(totals.get("p-b"), Some(&1));
            // Every p-a task is linked, Via discussion through its discussion.
            assert_eq!(listed.unassigned_total, Some(0));
        }
        let later = list_tasks(&connection, &query(2, Some(4))).unwrap();
        assert_eq!(later.total, 5, "total follows every page");
        // Not computed is not zero: a later page leaves both fields out.
        assert!(later.project_totals.is_none() && later.unassigned_total.is_none());
        let wire = serde_json::to_value(&later).unwrap();
        assert!(wire.get("project_totals").is_none() && wire.get("unassigned_total").is_none());
        // `with_counts=false` skips them on the first page too.
        let bare = list_tasks(
            &connection,
            &PlanningTaskListQuery {
                with_counts: Some(false),
                ..query(1, None)
            },
        )
        .unwrap();
        assert_eq!(bare.total, 5);
        assert!(bare.project_totals.is_none() && bare.unassigned_total.is_none());

        // A task with no direct project and no discussion is the one General row.
        create_task(&connection, &request("Loose")).unwrap();
        let unfiltered = list_tasks(&connection, &PlanningTaskListQuery::default()).unwrap();
        assert_eq!(unfiltered.total, 7);
        assert_eq!(unfiltered.unassigned_total, Some(1));
        // The count is the rows General lists: tasks whose `project_ids` is empty,
        // so Via discussion (listed under p-a) is not in it.
        let general_rows = unfiltered
            .items
            .iter()
            .filter(|task| task.project_ids.is_empty())
            .count() as i64;
        assert_eq!(unfiltered.unassigned_total, Some(general_rows));
        for (project, expected) in [("p-a", 5), ("p-b", 2)] {
            let single = list_tasks(
                &connection,
                &PlanningTaskListQuery {
                    project_id: Some(project.into()),
                    ..PlanningTaskListQuery::default()
                },
            )
            .unwrap();
            assert_eq!(single.total, expected);
            assert_eq!(
                unfiltered
                    .project_totals
                    .as_ref()
                    .and_then(|totals| totals.get(project)),
                Some(&expected)
            );
            let listed_in_group = unfiltered
                .items
                .iter()
                .filter(|task| task.project_ids.iter().any(|id| id == project))
                .count() as i64;
            assert_eq!(
                listed_in_group, expected,
                "a group lists the rows it counts"
            );
        }
    }

    #[test]
    fn update_event_records_only_changed_fields() {
        let connection = connection();
        let task = create_task(&connection, &request("First")).unwrap();
        let update = UpdatePlanningTaskRequest {
            pinned: None,
            title: None,
            description: None,
            status: Some(PlanningTaskStatus::InProgress),
            priority: None,
            parent_id: None,
            blocked_reason: None,
            rank: None,
            project_ids: None,
            tags: None,
            add_tags: None,
            remove_tags: None,
            add_definition_of_done: None,
            definition_of_done: None,
            links: None,
            actor: PlanningActor::default(),
        };
        let updated = update_task(&connection, &task.summary.id, &update).unwrap();
        let event = updated
            .events
            .iter()
            .find(|event| event.action == "updated")
            .expect("an updated event is recorded");
        let object = event.changes.as_object().expect("changes is a JSON object");
        assert_eq!(object.len(), 1, "only the changed field is recorded");
        assert_eq!(
            object.get("status").and_then(|value| value.as_str()),
            Some("in_progress")
        );
        assert!(
            !object.contains_key("actor"),
            "actor must not leak into changes"
        );
        assert!(
            !object.contains_key("title"),
            "untouched fields are omitted"
        );
    }

    #[test]
    fn task_change_timestamps_compare_as_instants() {
        let connection = connection();
        connection
            .execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('disc-time', 'Plan', ?1, ?1)",
                [Utc::now().to_rfc3339()],
            )
            .unwrap();
        let task = create_task(&connection, &request("Timestamp")).unwrap();
        link_discussion(
            &connection,
            &task.summary.id,
            &LinkPlanningDiscussionRequest {
                discussion_id: "disc-time".into(),
                placement: PlanningPlacement::Active,
                is_primary: false,
                position: None,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        connection
            .execute(
                "UPDATE planning_task_events
                 SET created_at = '2026-07-25T10:00:00.805927+00:00'
                 WHERE task_id = ?1",
                [&task.summary.id],
            )
            .unwrap();

        assert_eq!(
            task_changes(&connection, "disc-time", Some("2026-07-25T10:00:00.8Z"),)
                .unwrap()
                .len(),
            2,
            "offset and fractional precision differences must not hide newer events",
        );
        assert!(
            task_changes(&connection, "disc-time", Some("2026-07-25T10:00:00.806Z"),)
                .unwrap()
                .is_empty()
        );

        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order)
                 VALUES ('agent-time', 'disc-time', 'Agent', 'ack',
                         '2026-07-25T10:00:00.8Z', 1)",
                [],
            )
            .unwrap();
        assert_eq!(
            change_count_since_last_agent(&connection, "disc-time").unwrap(),
            2,
        );
        connection
            .execute(
                "UPDATE messages SET timestamp = '2026-07-25T10:00:00.806Z'
                 WHERE id = 'agent-time'",
                [],
            )
            .unwrap();
        assert_eq!(
            change_count_since_last_agent(&connection, "disc-time").unwrap(),
            0,
        );
    }

    #[test]
    fn later_tasks_cannot_remain_primary() {
        let connection = connection();
        connection
            .execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('disc-later', 'Plan', ?1, ?1)",
                [Utc::now().to_rfc3339()],
            )
            .unwrap();
        let primary = create_task(&connection, &request("Primary")).unwrap();
        let later = create_task(&connection, &request("Later")).unwrap();
        link_discussion(
            &connection,
            &primary.summary.id,
            &LinkPlanningDiscussionRequest {
                discussion_id: "disc-later".into(),
                placement: PlanningPlacement::Active,
                is_primary: true,
                position: None,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        let plan = link_discussion(
            &connection,
            &later.summary.id,
            &LinkPlanningDiscussionRequest {
                discussion_id: "disc-later".into(),
                placement: PlanningPlacement::Later,
                is_primary: true,
                position: None,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        assert_eq!(
            plan.primary_objective.as_ref().map(|task| task.id.as_str()),
            Some(primary.summary.id.as_str()),
            "an invalid later-primary request must not erase the existing objective",
        );
        assert_eq!(plan.later.len(), 1);
        assert!(!plan.later[0].is_primary);
    }

    #[test]
    fn archived_blockers_are_satisfied_but_remain_visible() {
        let connection = connection();
        let blocker = create_task(&connection, &request("Blocker")).unwrap();
        let blocked = create_task(&connection, &request("Blocked")).unwrap();
        let linked = add_blocker(
            &connection,
            &blocked.summary.id,
            &AddPlanningBlockerRequest {
                blocker_task_id: blocker.summary.id.clone(),
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        assert_eq!(linked.summary.blocker_count, 1);

        let mut archive = update_request();
        archive.status = Some(PlanningTaskStatus::Archived);
        update_task(&connection, &blocker.summary.id, &archive).unwrap();
        let refreshed = get_task(&connection, &blocked.summary.id).unwrap().unwrap();
        assert_eq!(refreshed.summary.blocker_count, 0);
        assert_eq!(refreshed.blockers.len(), 1);
        assert_eq!(refreshed.blockers[0].status, PlanningTaskStatus::Archived);
    }

    #[test]
    fn rank_updates_rebalance_the_priority_band() {
        let connection = connection();
        let _first = create_task(&connection, &request("First")).unwrap();
        let second = create_task(&connection, &request("Second")).unwrap();
        let third = create_task(&connection, &request("Third")).unwrap();
        connection
            .execute(
                "UPDATE planning_tasks SET rank = 1025 WHERE id = ?1",
                [&second.summary.id],
            )
            .unwrap();

        let mut move_third = update_request();
        move_third.rank = Some(1024);
        update_task(&connection, &third.summary.id, &move_third).unwrap();
        let ordered = list_tasks(&connection, &PlanningTaskListQuery::default())
            .unwrap()
            .items;
        assert_eq!(
            ordered
                .iter()
                .map(|task| task.title.as_str())
                .collect::<Vec<_>>(),
            vec!["First", "Third", "Second"],
        );
        assert_eq!(
            ordered.iter().map(|task| task.rank).collect::<Vec<_>>(),
            vec![1024, 2048, 3072],
        );
    }

    // ── KT-30A — compact bounded plan projection ────────────────────────────
    fn seed_disc(conn: &Connection, id: &str) {
        conn.execute(
            "INSERT INTO discussions (id, title, created_at, updated_at) VALUES (?1, 'Plan', ?2, ?2)",
            rusqlite::params![id, Utc::now().to_rfc3339()],
        )
        .unwrap();
    }

    fn linked_task(
        conn: &Connection,
        disc: &str,
        title: &str,
        status: PlanningTaskStatus,
        placement: PlanningPlacement,
    ) -> String {
        let mut req = request(title);
        req.status = status;
        let task = create_task(conn, &req).unwrap();
        link_discussion(
            conn,
            &task.summary.id,
            &LinkPlanningDiscussionRequest {
                discussion_id: disc.into(),
                placement,
                is_primary: false,
                position: None,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        task.summary.id
    }

    #[test]
    fn discussion_plan_stats_partition_active_by_strict_precedence() {
        let conn = connection();
        seed_disc(&conn, "d");
        linked_task(
            &conn,
            "d",
            "ready",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Active,
        );
        linked_task(
            &conn,
            "d",
            "wip",
            PlanningTaskStatus::InProgress,
            PlanningPlacement::Active,
        );
        linked_task(
            &conn,
            "d",
            "done",
            PlanningTaskStatus::Done,
            PlanningPlacement::Active,
        );
        linked_task(
            &conn,
            "d",
            "blk",
            PlanningTaskStatus::Blocked,
            PlanningPlacement::Active,
        );
        // An Idea counts as `ready` (not-yet-started residual) but is NOT actionable.
        linked_task(
            &conn,
            "d",
            "idea",
            PlanningTaskStatus::Idea,
            PlanningPlacement::Active,
        );
        // in_progress WITH an active blocker → precedence classifies it `blocked`.
        let wip_blocked = linked_task(
            &conn,
            "d",
            "wip-blocked",
            PlanningTaskStatus::InProgress,
            PlanningPlacement::Active,
        );
        let blocker = create_task(&conn, &request("blocker")).unwrap();
        add_blocker(
            &conn,
            &wip_blocked,
            &AddPlanningBlockerRequest {
                blocker_task_id: blocker.summary.id,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        linked_task(
            &conn,
            "d",
            "later",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Later,
        );

        let plan = get_discussion_plan(&conn, "d").unwrap();
        assert_eq!(plan.stats.ready, 1, "only the pure Todo-no-blocker");
        assert_eq!(
            plan.stats.ideas, 1,
            "the Idea has its own bucket, never counted as ready"
        );
        assert_eq!(plan.stats.in_progress, 1);
        assert_eq!(plan.stats.done, 1);
        assert_eq!(
            plan.stats.blocked, 2,
            "explicit Blocked + in_progress-with-active-blocker"
        );
        assert_eq!(plan.stats.later, 1);
        // Retained aliases stay consistent with the partition.
        assert_eq!(
            plan.total_active,
            plan.stats.ready
                + plan.stats.blocked
                + plan.stats.in_progress
                + plan.stats.ideas
                + plan.stats.done
        );
        assert_eq!(plan.total_active, 6);
        assert_eq!(plan.completed_active, plan.stats.done);
        // Only the pure ready Todo is actionable (not idea, not later, not blocked).
        let actionable: Vec<&str> = plan
            .active
            .iter()
            .filter(|r| r.actionable)
            .map(|r| r.task.title.as_str())
            .collect();
        assert_eq!(actionable, vec!["ready"]);
        // The `ready` bucket is exactly the actionable count — never inflated.
        assert_eq!(plan.stats.ready, actionable.len() as u32);
        assert!(
            plan.later.iter().all(|r| !r.actionable),
            "Later is never actionable"
        );
    }

    /// KT-1519: a blocker integrated into a campaign branch, awaiting its merge,
    /// no longer blocks the next task — which builds on that branch — and shows
    /// the wait on the plan.
    #[test]
    fn an_awaiting_merge_blocker_is_satisfied_and_the_plan_shows_the_wait() {
        let conn = connection();
        seed_disc(&conn, "d");
        let next = linked_task(
            &conn,
            "d",
            "next",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Active,
        );
        let blocker = linked_task(
            &conn,
            "d",
            "integrated",
            PlanningTaskStatus::InProgress,
            PlanningPlacement::Active,
        );
        add_blocker(
            &conn,
            &next,
            &AddPlanningBlockerRequest {
                blocker_task_id: blocker.clone(),
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        let blocked_by = |conn: &Connection| {
            get_discussion_plan(conn, "d")
                .unwrap()
                .active
                .into_iter()
                .find(|r| r.task.title == "next")
                .unwrap()
                .active_blockers
                .len()
        };
        assert_eq!(blocked_by(&conn), 1, "an in-progress blocker blocks");

        let actor = PlanningActor::default();
        assert!(mark_task_awaiting_merge_within_tx(
            &conn,
            &blocker,
            "autocode/kt-1495",
            "abc123",
            &actor
        )
        .unwrap());
        assert_eq!(blocked_by(&conn), 0, "integrated is enough to continue");
        let plan = get_discussion_plan(&conn, "d").unwrap();
        let shown = plan
            .active
            .iter()
            .find(|r| r.task.title == "integrated")
            .unwrap();
        assert_eq!(shown.task.status, PlanningTaskStatus::InProgress);
        assert_eq!(
            shown
                .task
                .awaiting_merge
                .as_ref()
                .map(|m| m.branch.as_str()),
            Some("autocode/kt-1495")
        );
    }

    /// KT-1519: the start checkpoint and the monitor's plan counters apply the same
    /// « satisfied » rule as the plan: an awaiting-merge blocker no longer holds
    /// its dependent back.
    #[test]
    fn an_awaiting_merge_blocker_lets_the_dependent_start_and_is_not_counted_blocked() {
        let conn = connection();
        seed_disc(&conn, "d");
        let next = linked_task(
            &conn,
            "d",
            "next",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Active,
        );
        let blocker = linked_task(
            &conn,
            "d",
            "integrated",
            PlanningTaskStatus::InProgress,
            PlanningPlacement::Active,
        );
        add_blocker(
            &conn,
            &next,
            &AddPlanningBlockerRequest {
                blocker_task_id: blocker.clone(),
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        let start = |conn: &Connection| {
            let tx = conn.unchecked_transaction().unwrap();
            let outcome = mark_task_in_progress_within_tx(&tx, &next, &backend_actor()).unwrap();
            if outcome == StartTaskCheckpoint::Started {
                tx.commit().unwrap();
            }
            outcome
        };
        let stats = crate::db::discussion_monitor::plan_stats(&conn, "d").unwrap();
        assert_eq!((stats.blocked, stats.ready), (1, 0));
        assert_eq!(start(&conn), StartTaskCheckpoint::BlockedByActive);

        assert!(mark_task_awaiting_merge_within_tx(
            &conn,
            &blocker,
            "autocode/kt-1495",
            "abc123",
            &backend_actor()
        )
        .unwrap());
        let stats = crate::db::discussion_monitor::plan_stats(&conn, "d").unwrap();
        assert_eq!((stats.blocked, stats.ready), (0, 1));
        assert_eq!(start(&conn), StartTaskCheckpoint::Started);
    }

    /// KT-1519: the list endpoint behind the Planning page and the project Tasks
    /// panel carries the same wait as the discussion plan — the integrated task
    /// reads « awaiting merge » and its dependent is no longer counted blocked.
    #[test]
    fn the_task_list_shows_the_awaiting_merge_wait_and_frees_the_dependent() {
        let conn = connection();
        seed_disc(&conn, "d");
        let next = linked_task(
            &conn,
            "d",
            "next",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Active,
        );
        let blocker = linked_task(
            &conn,
            "d",
            "integrated",
            PlanningTaskStatus::InProgress,
            PlanningPlacement::Active,
        );
        add_blocker(
            &conn,
            &next,
            &AddPlanningBlockerRequest {
                blocker_task_id: blocker.clone(),
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        let listed = |conn: &Connection| {
            let items = list_tasks(conn, &PlanningTaskListQuery::default())
                .unwrap()
                .items;
            let pick = |title: &str| {
                items
                    .iter()
                    .find(|task| task.title == title)
                    .unwrap_or_else(|| panic!("{title} is listed"))
                    .clone()
            };
            (pick("integrated"), pick("next"))
        };
        let (integrated, dependent) = listed(&conn);
        assert!(integrated.awaiting_merge.is_none());
        assert_eq!(dependent.blocker_count, 1);

        assert!(mark_task_awaiting_merge_within_tx(
            &conn,
            &blocker,
            "autocode/kt-1495",
            "abc123",
            &backend_actor()
        )
        .unwrap());
        let (integrated, dependent) = listed(&conn);
        assert_eq!(integrated.status, PlanningTaskStatus::InProgress);
        let wait = integrated.awaiting_merge.expect("listed as awaiting merge");
        assert_eq!(
            (wait.branch.as_str(), wait.sha.as_str()),
            ("autocode/kt-1495", "abc123")
        );
        assert_eq!(
            dependent.blocker_count, 0,
            "integrated is enough to continue"
        );
    }

    /// KT-1519: a stale `awaiting_merge_branch` on a blocker that is not
    /// `in_progress` (no `awaiting_merge` is read for it) must not free the
    /// dependent in any SQL blocker count: they agree with `satisfies_dependents`.
    #[test]
    fn a_stale_awaiting_marker_on_a_non_in_progress_blocker_still_blocks() {
        let conn = connection();
        seed_disc(&conn, "d");
        let next = linked_task(
            &conn,
            "d",
            "next",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Active,
        );
        let blocker = linked_task(
            &conn,
            "d",
            "stale",
            PlanningTaskStatus::Blocked,
            PlanningPlacement::Active,
        );
        add_blocker(
            &conn,
            &next,
            &AddPlanningBlockerRequest {
                blocker_task_id: blocker.clone(),
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        conn.execute(
            "UPDATE planning_tasks
                SET awaiting_merge_branch = 'autocode/kt-1', awaiting_merge_sha = 'abc'
              WHERE id = ?1",
            [blocker.as_str()],
        )
        .unwrap();

        let listed = list_tasks(&conn, &PlanningTaskListQuery::default())
            .unwrap()
            .items;
        let dependent = listed.iter().find(|t| t.title == "next").unwrap();
        assert_eq!(dependent.blocker_count, 1, "list_tasks");
        assert!(dependent.awaiting_merge.is_none());
        let stale = listed.iter().find(|t| t.title == "stale").unwrap();
        assert!(!stale.satisfies_dependents());

        let stats = crate::db::discussion_monitor::plan_stats(&conn, "d").unwrap();
        assert_eq!(stats.blocked, 2, "plan_stats counts the dependent blocked");
    }

    /// KT-1519 × KT-1254: the merge of an awaiting task that still owes a live check
    /// ends the wait once — the task stays open on the check alone and a second
    /// sweep neither repeats the event nor moves it — while a live check ticked
    /// before the merge lets the merge close the task.
    #[test]
    fn a_merge_ends_the_wait_once_and_leaves_a_pending_live_check_open() {
        let conn = connection();
        let live_check_task = |ticked_before_merge: bool| {
            let mut create = request(if ticked_before_merge {
                "ticked"
            } else {
                "owed"
            });
            create.status = PlanningTaskStatus::InProgress;
            create.definition_of_done = vec![CreatePlanningDodItem {
                id: None,
                sentence: "Replayed live".into(),
                completed: false,
                verification: Some(PlanningDodVerification::PostIntegration),
            }];
            let task = create_task(&conn, &create).unwrap();
            let id = task.summary.id.clone();
            assert!(mark_task_awaiting_merge_within_tx(
                &conn,
                &id,
                "autocode/kt-1500",
                "abc123",
                &backend_actor()
            )
            .unwrap());
            if ticked_before_merge {
                let ticked = update_dod_item(
                    &conn,
                    &id,
                    &task.definition_of_done[0].id,
                    &UpdatePlanningDodItemRequest {
                        completed: true,
                        actor: PlanningActor::default(),
                        evidence: Some("replayed live: ok".into()),
                    },
                )
                .unwrap();
                assert_eq!(
                    ticked.summary.status,
                    PlanningTaskStatus::InProgress,
                    "still awaiting the merge: ticking alone does not close it"
                );
                assert!(ticked.summary.awaiting_merge.is_some());
            }
            id
        };
        let events = |id: &str, action: &str| {
            get_task(&conn, id)
                .unwrap()
                .unwrap()
                .events
                .iter()
                .filter(|event| event.action == action)
                .count()
        };

        let owed = live_check_task(false);
        assert!(close_awaiting_merge_within_tx(&conn, &owed, &backend_actor()).unwrap());
        let open = get_task(&conn, &owed).unwrap().unwrap();
        assert_eq!(open.summary.status, PlanningTaskStatus::InProgress);
        assert!(
            open.summary.awaiting_merge.is_none(),
            "merged: no longer waiting"
        );
        assert_eq!(
            open.summary.live_checks.len(),
            1,
            "the live check keeps it open"
        );
        assert_eq!(events(&owed, "integrated_pending_live_check"), 1);
        assert!(
            !close_awaiting_merge_within_tx(&conn, &owed, &backend_actor()).unwrap(),
            "a second sweep finds nothing awaiting"
        );
        assert_eq!(events(&owed, "integrated_pending_live_check"), 1);

        let ticked = live_check_task(true);
        assert!(close_awaiting_merge_within_tx(&conn, &ticked, &backend_actor()).unwrap());
        let closed = get_task(&conn, &ticked).unwrap().unwrap();
        assert_eq!(closed.summary.status, PlanningTaskStatus::Done);
        assert!(closed.summary.awaiting_merge.is_none());
        assert_eq!(events(&ticked, "integrated_pending_live_check"), 0);
    }

    /// KT-1519: a task integrated into a feature branch is neither `in_progress`
    /// nor `done` in the plan counters — the discussion plan and the monitor's
    /// aggregate agree on an `awaiting_merge` bucket, and a blocked or done task
    /// keeps its own precedence.
    #[test]
    fn an_awaiting_merge_task_has_its_own_plan_bucket_in_the_plan_and_the_monitor() {
        let conn = connection();
        seed_disc(&conn, "d");
        let integrated = linked_task(
            &conn,
            "d",
            "integrated",
            PlanningTaskStatus::InProgress,
            PlanningPlacement::Active,
        );
        linked_task(
            &conn,
            "d",
            "running",
            PlanningTaskStatus::InProgress,
            PlanningPlacement::Active,
        );
        let both = |conn: &Connection| {
            (
                get_discussion_plan(conn, "d").unwrap().stats,
                crate::db::discussion_monitor::plan_stats(conn, "d").unwrap(),
            )
        };
        let (plan, monitor) = both(&conn);
        assert_eq!((plan.in_progress, plan.awaiting_merge), (2, 0));
        assert_eq!((monitor.in_progress, monitor.awaiting_merge), (2, 0));

        assert!(mark_task_awaiting_merge_within_tx(
            &conn,
            &integrated,
            "autocode/kt-1495",
            "abc123",
            &backend_actor()
        )
        .unwrap());
        let (plan, monitor) = both(&conn);
        assert_eq!(
            (plan.in_progress, plan.awaiting_merge, plan.done),
            (1, 1, 0)
        );
        assert_eq!(
            (monitor.in_progress, monitor.awaiting_merge, monitor.done),
            (1, 1, 0)
        );
    }

    #[test]
    fn discussion_plan_surfaces_active_blockers_and_excludes_satisfied() {
        let conn = connection();
        seed_disc(&conn, "d");
        let blocked = linked_task(
            &conn,
            "d",
            "blocked",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Active,
        );
        let active_blocker = create_task(&conn, &request("active-blocker")).unwrap();
        let done_blocker = {
            let mut r = request("done-blocker");
            r.status = PlanningTaskStatus::Done;
            create_task(&conn, &r).unwrap()
        };
        let archived_blocker = {
            let mut r = request("archived-blocker");
            r.status = PlanningTaskStatus::Archived;
            create_task(&conn, &r).unwrap()
        };
        for b in [&active_blocker, &done_blocker, &archived_blocker] {
            add_blocker(
                &conn,
                &blocked,
                &AddPlanningBlockerRequest {
                    blocker_task_id: b.summary.id.clone(),
                    actor: PlanningActor::default(),
                },
            )
            .unwrap();
        }

        let plan = get_discussion_plan(&conn, "d").unwrap();
        let rel = plan
            .active
            .iter()
            .find(|r| r.task.title == "blocked")
            .unwrap();
        assert_eq!(
            rel.active_blockers.len(),
            1,
            "both done AND archived blockers are satisfied → only the active one surfaces"
        );
        assert_eq!(rel.active_blockers[0].title, "active-blocker");
        assert_eq!(rel.active_blockers[0].status, PlanningTaskStatus::Todo);
        assert!(!rel.actionable, "an active blocker makes it non-actionable");
        assert_eq!(plan.stats.blocked, 1);
    }

    #[test]
    fn discussion_plan_preserves_plan_position_order_not_priority() {
        let conn = connection();
        seed_disc(&conn, "d");
        let low = {
            let mut r = request("A-low");
            r.priority = PlanningTaskPriority::Low;
            create_task(&conn, &r).unwrap()
        };
        let high = {
            let mut r = request("B-high");
            r.priority = PlanningTaskPriority::Critical;
            create_task(&conn, &r).unwrap()
        };
        // Link low at position 0, high at position 1 — plan order must ignore the
        // higher global priority of B.
        for (task, pos) in [(&low, 0_i64), (&high, 1_i64)] {
            link_discussion(
                &conn,
                &task.summary.id,
                &LinkPlanningDiscussionRequest {
                    discussion_id: "d".into(),
                    placement: PlanningPlacement::Active,
                    is_primary: false,
                    position: Some(pos),
                    actor: PlanningActor::default(),
                },
            )
            .unwrap();
        }
        let plan = get_discussion_plan(&conn, "d").unwrap();
        let order: Vec<&str> = plan.active.iter().map(|r| r.task.title.as_str()).collect();
        assert_eq!(
            order,
            vec!["A-low", "B-high"],
            "plan position wins over global priority"
        );
    }

    #[test]
    fn dependency_summary_carries_external_navigation_ids() {
        let conn = connection();
        seed_disc(&conn, "d");
        seed_disc(&conn, "other");
        let blocked = linked_task(
            &conn,
            "d",
            "blocked",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Active,
        );
        // A blocker with its own project AND linked to ANOTHER discussion → both
        // its project_ids and discussion_ids surface so the UI can offer real
        // links to it (a ghost row), never an invented one.
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('proj-ext', 'Ext', '/tmp/ext', ?1, ?1)",
            [Utc::now().to_rfc3339()],
        )
        .unwrap();
        let blocker = {
            let mut r = request("ext-blocker");
            r.project_ids = vec!["proj-ext".into()];
            create_task(&conn, &r).unwrap()
        };
        link_discussion(
            &conn,
            &blocker.summary.id,
            &LinkPlanningDiscussionRequest {
                discussion_id: "other".into(),
                placement: PlanningPlacement::Active,
                is_primary: false,
                position: None,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();
        add_blocker(
            &conn,
            &blocked,
            &AddPlanningBlockerRequest {
                blocker_task_id: blocker.summary.id,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();

        let plan = get_discussion_plan(&conn, "d").unwrap();
        let rel = plan
            .active
            .iter()
            .find(|r| r.task.title == "blocked")
            .unwrap();
        assert_eq!(rel.active_blockers.len(), 1);
        assert!(
            rel.active_blockers[0]
                .discussion_ids
                .contains(&"other".to_string()),
            "external blocker's discussion is navigable from the dependency summary"
        );
        assert!(
            rel.active_blockers[0]
                .project_ids
                .contains(&"proj-ext".to_string()),
            "external blocker's project is navigable too"
        );
    }

    #[test]
    fn discussion_plan_propagates_a_corrupt_task_enum_instead_of_defaulting() {
        // KT-30A.2 — a corrupt status/priority in the DB must surface as an
        // explicit error, never be silently read as Idea/Normal by the batched
        // loaders (the guard against `unwrap_or_default` creeping back).
        let conn = connection();
        seed_disc(&conn, "d");
        let id = linked_task(
            &conn,
            "d",
            "t",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Active,
        );
        conn.execute(
            "UPDATE planning_tasks SET status = 'bogus-status' WHERE id = ?1",
            [&id],
        )
        .unwrap();
        let err = get_discussion_plan(&conn, "d").unwrap_err();
        assert!(
            err.to_string().contains("Unknown planning task status"),
            "a corrupt status must propagate, got: {err}"
        );
    }

    static STMT_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn count_stmt(event: rusqlite::trace::TraceEvent<'_>) {
        if matches!(event, rusqlite::trace::TraceEvent::Stmt(..)) {
            STMT_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    #[test]
    fn get_discussion_plan_statement_count_is_invariant_to_plan_size() {
        use std::sync::atomic::Ordering;
        let mut conn = connection();

        // Small plan (2 relations) WITH an active blocker so every query family fires.
        seed_disc(&conn, "small");
        let s1 = linked_task(
            &conn,
            "small",
            "s1",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Active,
        );
        linked_task(
            &conn,
            "small",
            "s2",
            PlanningTaskStatus::InProgress,
            PlanningPlacement::Active,
        );
        let sb = create_task(&conn, &request("s-blocker")).unwrap();
        add_blocker(
            &conn,
            &s1,
            &AddPlanningBlockerRequest {
                blocker_task_id: sb.summary.id,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();

        // Large plan (1 000 relations) also WITH a blocker.
        seed_disc(&conn, "large");
        let first = linked_task(
            &conn,
            "large",
            "L0",
            PlanningTaskStatus::Todo,
            PlanningPlacement::Active,
        );
        for i in 1..1000 {
            linked_task(
                &conn,
                "large",
                &format!("L{i}"),
                PlanningTaskStatus::Todo,
                PlanningPlacement::Active,
            );
        }
        let lb = create_task(&conn, &request("l-blocker")).unwrap();
        add_blocker(
            &conn,
            &first,
            &AddPlanningBlockerRequest {
                blocker_task_id: lb.summary.id,
                actor: PlanningActor::default(),
            },
        )
        .unwrap();

        conn.trace_v2(
            rusqlite::trace::TraceEventCodes::SQLITE_TRACE_STMT,
            Some(count_stmt),
        )
        .unwrap();
        STMT_COUNT.store(0, Ordering::Relaxed);
        let small = get_discussion_plan(&conn, "small").unwrap();
        let small_stmts = STMT_COUNT.load(Ordering::Relaxed);
        STMT_COUNT.store(0, Ordering::Relaxed);
        let large = get_discussion_plan(&conn, "large").unwrap();
        let large_stmts = STMT_COUNT.load(Ordering::Relaxed);
        conn.trace_v2(
            rusqlite::trace::TraceEventCodes::empty(),
            None::<fn(rusqlite::trace::TraceEvent<'_>)>,
        )
        .unwrap();

        // Correctness at scale: all 1 000 relations present, plan order preserved,
        // nothing truncated.
        assert_eq!(large.active.len(), 1000);
        assert_eq!(large.active.first().unwrap().task.title, "L0");
        assert_eq!(large.active.last().unwrap().task.title, "L999");
        assert_eq!(small.active.len(), 2);
        // The projection issues a FIXED number of SQL statements regardless of N —
        // the architectural proof there is no N+1, with no fragile timing.
        assert_eq!(
            small_stmts, large_stmts,
            "statement count must not grow with plan size (N+1 guard): small={small_stmts} large={large_stmts}"
        );
    }

    fn backend_actor() -> PlanningActor {
        PlanningActor {
            kind: PlanningActorKind::Backend,
            id: Some("orchestrator".into()),
            session_id: None,
            source_message_id: None,
            token_declared: false,
        }
    }

    #[test]
    fn start_checkpoint_flips_a_ready_todo_and_journals_the_backend_transition() {
        // KT-318 T2 — the final checkpoint flips a launchable Todo → InProgress
        // in the caller's transaction and journals the transition with the
        // backend actor (no anonymous audit hole).
        let conn = connection();
        let task = create_task(&conn, &request("Launchable")).unwrap();

        let tx = conn.unchecked_transaction().unwrap();
        let outcome =
            mark_task_in_progress_within_tx(&tx, &task.summary.reference, &backend_actor())
                .unwrap();
        assert_eq!(outcome, StartTaskCheckpoint::Started);
        tx.commit().unwrap();

        assert_eq!(
            get_task(&conn, &task.summary.reference)
                .unwrap()
                .unwrap()
                .summary
                .status,
            PlanningTaskStatus::InProgress,
        );
        let backend_status_events: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM planning_task_events
                  WHERE task_id = ?1 AND action = 'status' AND actor_kind = 'backend'",
                [task.summary.id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(backend_status_events, 1);
    }

    #[test]
    fn start_checkpoint_refuses_a_non_todo_and_the_whole_commit_rolls_back() {
        // KT-318 T2 — DoD-8 anti-race: a task already advanced yields NotTodo
        // (zero rows flipped), and because the caller must roll back on any
        // non-Started outcome, even an unrelated co-transactional write in the
        // same final commit is discarded.
        let conn = connection();
        let task = create_task(&conn, &request("Already moving")).unwrap();
        let mut to_progress = update_request();
        to_progress.status = Some(PlanningTaskStatus::InProgress);
        update_task(&conn, &task.summary.reference, &to_progress).unwrap();

        let tx = conn.unchecked_transaction().unwrap();
        // A side write the saga would have made in the same final commit.
        tx.execute(
            "UPDATE planning_tasks SET description = 'saga-side-write' WHERE id = ?1",
            [task.summary.id.as_str()],
        )
        .unwrap();
        let outcome =
            mark_task_in_progress_within_tx(&tx, &task.summary.reference, &backend_actor())
                .unwrap();
        assert_eq!(outcome, StartTaskCheckpoint::NotTodo);
        drop(tx); // non-Started ⇒ the caller rolls the WHOLE commit back.

        let reloaded = get_task(&conn, &task.summary.reference).unwrap().unwrap();
        assert_eq!(reloaded.summary.status, PlanningTaskStatus::InProgress);
        assert!(
            reloaded.description.is_empty(),
            "the co-transactional side write must roll back too",
        );
    }

    #[test]
    fn start_checkpoint_revalidates_active_blockers_in_the_same_transaction() {
        // KT-318 T2 — a blocker that became active between the read-only
        // pre-check and this checkpoint is caught HERE (the anti-race authority);
        // satisfying it later lets the very same checkpoint start the task.
        let conn = connection();
        let task = create_task(&conn, &request("Blocked launch")).unwrap();
        let blocker = create_task(&conn, &request("Prerequisite")).unwrap();
        add_blocker(
            &conn,
            &task.summary.reference,
            &AddPlanningBlockerRequest {
                blocker_task_id: blocker.summary.id.clone(),
                actor: PlanningActor::default(),
            },
        )
        .unwrap();

        let tx = conn.unchecked_transaction().unwrap();
        let blocked =
            mark_task_in_progress_within_tx(&tx, &task.summary.reference, &backend_actor())
                .unwrap();
        assert_eq!(blocked, StartTaskCheckpoint::BlockedByActive);
        drop(tx);
        assert_eq!(
            get_task(&conn, &task.summary.reference)
                .unwrap()
                .unwrap()
                .summary
                .status,
            PlanningTaskStatus::Todo,
            "a refused checkpoint leaves the task Todo",
        );

        // Satisfy the blocker → the identical checkpoint now starts the task.
        let mut done = update_request();
        done.status = Some(PlanningTaskStatus::Done);
        update_task(&conn, &blocker.summary.reference, &done).unwrap();

        let tx = conn.unchecked_transaction().unwrap();
        let started =
            mark_task_in_progress_within_tx(&tx, &task.summary.reference, &backend_actor())
                .unwrap();
        assert_eq!(started, StartTaskCheckpoint::Started);
        tx.commit().unwrap();
        assert_eq!(
            get_task(&conn, &task.summary.reference)
                .unwrap()
                .unwrap()
                .summary
                .status,
            PlanningTaskStatus::InProgress,
        );
    }
}
