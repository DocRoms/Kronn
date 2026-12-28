use anyhow::{Context, Result};
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::models::ActiveAgentDispatch;
use crate::models::AgentType;

use super::parse_dt;

pub const MAX_DISPATCH_ATTEMPTS: u32 = 5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispatchStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl DispatchStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Running => "Running",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }

    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "Pending" => Ok(Self::Pending),
            "Running" => Ok(Self::Running),
            "Completed" => Ok(Self::Completed),
            "Failed" => Ok(Self::Failed),
            "Cancelled" => Ok(Self::Cancelled),
            other => anyhow::bail!("unknown dispatch status: {other}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AgentDispatchJob {
    pub id: String,
    pub discussion_id: String,
    pub trigger_message_id: String,
    pub trigger_sort_order: i64,
    pub dedupe_key: String,
    pub agent_override: Option<AgentType>,
    pub chain_prompt_ids: Vec<String>,
    pub next_chain_index: usize,
    pub batch_item: Option<String>,
    pub group_id: Option<String>,
    pub group_concurrency_limit: Option<u32>,
    pub status: DispatchStatus,
    pub attempts: u32,
    pub turn_attempts: u32,
    pub available_at: DateTime<Utc>,
    pub claimed_at: Option<DateTime<Utc>>,
    /// First instant at which the global agent permit was acquired and the
    /// native/HTTP runtime was about to be invoked. Unlike `claimed_at`, this
    /// excludes time spent queued behind the process-wide semaphore.
    pub agent_started_at: Option<DateTime<Utc>>,
    pub completed_at: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    /// Machine-readable terminal cause. In particular `quota_exhausted` must
    /// never be treated as a process crash by the watchdog.
    pub failure_kind: Option<String>,
    pub watchdog_redispatches: u32,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub progress_phase: Option<String>,
    pub progress_detail: Option<String>,
    pub last_progress_at: Option<DateTime<Utc>>,
    /// Exact named external API connection selected for this responder.
    /// `AgentType::Custom` is shared by every non-legacy OpenAI-compatible
    /// connection, so this identity must survive queueing and retries.
    pub connection_id: Option<String>,
}

pub struct NewAgentDispatchJob<'a> {
    pub id: &'a str,
    pub discussion_id: &'a str,
    pub trigger_message_id: &'a str,
    pub trigger_sort_order: i64,
    pub dedupe_key: &'a str,
    pub agent_override: Option<&'a AgentType>,
    pub chain_prompt_ids: &'a [String],
    pub batch_item: Option<&'a str>,
    pub group_id: Option<&'a str>,
    pub group_concurrency_limit: Option<u32>,
}

fn map_job(row: &Row<'_>) -> rusqlite::Result<AgentDispatchJob> {
    let agent_json: Option<String> = row.get(5)?;
    let chain_json: String = row.get(6)?;
    let status: String = row.get(11)?;
    let parse_error = |index: usize, error: anyhow::Error| {
        rusqlite::Error::FromSqlConversionFailure(index, rusqlite::types::Type::Text, error.into())
    };

    Ok(AgentDispatchJob {
        id: row.get(0)?,
        discussion_id: row.get(1)?,
        trigger_message_id: row.get(2)?,
        trigger_sort_order: row.get(3)?,
        dedupe_key: row.get(4)?,
        agent_override: agent_json
            .map(|value| serde_json::from_str(&value).map_err(|error| parse_error(5, error.into())))
            .transpose()?,
        chain_prompt_ids: serde_json::from_str(&chain_json)
            .map_err(|error| parse_error(6, error.into()))?,
        next_chain_index: row.get::<_, i64>(7)?.max(0) as usize,
        batch_item: row.get(8)?,
        group_id: row.get(9)?,
        group_concurrency_limit: row
            .get::<_, Option<i64>>(10)?
            .map(|value| value.max(1) as u32),
        status: DispatchStatus::parse(&status).map_err(|error| parse_error(11, error))?,
        attempts: row.get::<_, i64>(12)?.max(0) as u32,
        turn_attempts: row.get::<_, i64>(13)?.max(0) as u32,
        available_at: parse_dt(row.get(14)?),
        claimed_at: row.get::<_, Option<String>>(15)?.map(parse_dt),
        agent_started_at: row.get::<_, Option<String>>(16)?.map(parse_dt),
        completed_at: row.get::<_, Option<String>>(17)?.map(parse_dt),
        last_error: row.get(18)?,
        failure_kind: row.get(19)?,
        watchdog_redispatches: row.get::<_, i64>(20)?.max(0) as u32,
        created_at: parse_dt(row.get(21)?),
        updated_at: parse_dt(row.get(22)?),
        progress_phase: row.get(23)?,
        progress_detail: row.get(24)?,
        last_progress_at: row.get::<_, Option<String>>(25)?.map(parse_dt),
        connection_id: row.get(26)?,
    })
}

const JOB_COLUMNS: &str = "id, discussion_id, trigger_message_id, trigger_sort_order,
    dedupe_key, agent_override_json, chain_prompt_ids_json, next_chain_index,
    batch_item, group_id, group_concurrency_limit, status, attempts, turn_attempts,
    available_at, claimed_at, agent_started_at, completed_at, last_error,
    failure_kind, watchdog_redispatches, created_at, updated_at,
    progress_phase, progress_detail, last_progress_at, connection_id";

pub fn list_active_for_discussion(
    conn: &Connection,
    discussion_id: &str,
    default_agent: &AgentType,
) -> Result<Vec<ActiveAgentDispatch>> {
    let mut stmt = conn.prepare(
        "SELECT id, trigger_message_id, agent_override_json, status, attempts, last_error,
                connection_id, progress_phase
         FROM agent_dispatch_jobs
         WHERE discussion_id = ?1
           AND (status IN ('Pending', 'Running')
                -- A refused sibling used to be dropped here, so its placeholder
                -- simply vanished and the room showed nothing at all. The
                -- reason was written to `last_error` and could never reach a
                -- reader: the only way to learn why two of three agents did
                -- nothing was to query SQLite.
                --
                -- Only the turn in progress: a failure belongs beside the
                -- message it was refused on, and resurrecting every past one
                -- would bury the room in old news.
                OR (status = 'Failed'
                    AND trigger_sort_order = (
                        SELECT MAX(trigger_sort_order)
                          FROM agent_dispatch_jobs
                         WHERE discussion_id = ?1)))
         ORDER BY trigger_sort_order ASC, created_at ASC",
    )?;
    let rows = stmt.query_map([discussion_id], |row| {
        let override_json: Option<String> = row.get(2)?;
        let agent_type = override_json
            .as_deref()
            .and_then(|value| serde_json::from_str(value).ok())
            .unwrap_or_else(|| default_agent.clone());
        Ok(ActiveAgentDispatch {
            id: row.get(0)?,
            trigger_message_id: row.get(1)?,
            agent_type,
            status: row.get(3)?,
            attempts: Some(row.get::<_, i64>(4)?.max(0) as u32),
            last_error: row.get(5)?,
            connection_id: row.get(6)?,
            progress_phase: row.get(7)?,
            queue_position: None,
        })
    })?;
    let mut active = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .context("list active agent dispatches")?;
    for dispatch in active.iter_mut().filter(|job| job.status == "Pending") {
        dispatch.queue_position = task_worker_queue_position(conn, &dispatch.id)?;
    }
    Ok(active)
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<AgentDispatchJob>> {
    conn.query_row(
        &format!("SELECT {JOB_COLUMNS} FROM agent_dispatch_jobs WHERE id = ?1"),
        [id],
        map_job,
    )
    .optional()
    .map_err(Into::into)
}

/// Parse a stored `worker_agent_type` back to the typed identity: a value outside
/// the domain is a corrupt row, surfaced as a hard error rather than silently
/// dropping the worker's provider.
pub fn agent_type_from_db(s: &str) -> Result<AgentType> {
    Ok(match s {
        "ClaudeCode" => AgentType::ClaudeCode,
        "Codex" => AgentType::Codex,
        "OpenCode" => AgentType::OpenCode,
        "Vibe" => AgentType::Vibe,
        "GeminiCli" => AgentType::GeminiCli,
        "Kiro" => AgentType::Kiro,
        "CopilotCli" => AgentType::CopilotCli,
        "Ollama" => AgentType::Ollama,
        "LiteLlm" => AgentType::LiteLlm,
        "Nvidia" => AgentType::Nvidia,
        "Custom" => AgentType::Custom,
        other => anyhow::bail!("unknown worker_agent_type: {other}"),
    })
}

/// The running native turn a room agent's bridge context names, when it is
/// genuinely that turn: same room, same trigger, still Running, not a delegated
/// worker's dispatch, and run by `agent`. Anything else is `None`, so a forged
/// or stale context simply carries no authority.
pub fn running_room_agent_job(
    conn: &Connection,
    discussion_id: &str,
    dispatch_job_id: &str,
    source_message_id: &str,
    agent: &AgentType,
) -> Result<Option<AgentDispatchJob>> {
    let Some(job) = get(conn, dispatch_job_id)? else {
        return Ok(None);
    };
    if job.discussion_id != discussion_id
        || job.trigger_message_id != source_message_id
        || job.status != DispatchStatus::Running
        || conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_executions WHERE dispatch_job_id = ?1)",
            [dispatch_job_id],
            |row| row.get::<_, bool>(0),
        )?
    {
        return Ok(None);
    }
    let effective = match job.agent_override.clone() {
        Some(agent) => agent,
        None => {
            let room_agent: Option<String> = conn
                .query_row(
                    "SELECT agent FROM discussions WHERE id = ?1",
                    [discussion_id],
                    |row| row.get(0),
                )
                .optional()?;
            match room_agent {
                Some(value) => agent_type_from_db(&value)?,
                None => return Ok(None),
            }
        }
    };
    Ok((&effective == agent).then_some(job))
}

/// Rooms with a running turn of their own agents (those of `agent` only, when
/// given); a task worker's dispatch keeps its fixed policy and is left out.
pub fn rooms_with_running_turn(
    conn: &Connection,
    agent: Option<&AgentType>,
) -> Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT j.discussion_id, j.agent_override_json, d.agent FROM agent_dispatch_jobs j
         JOIN discussions d ON d.id = j.discussion_id
         WHERE j.status = 'Running'
           AND NOT EXISTS (SELECT 1 FROM task_executions e WHERE e.dispatch_job_id = j.id)",
    )?;
    let rows = statement
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut rooms = Vec::new();
    for (room, override_json, room_agent) in rows {
        let running = override_json
            .and_then(|json| serde_json::from_str::<AgentType>(&json).ok())
            .or_else(|| agent_type_from_db(&room_agent).ok());
        if agent.is_none_or(|wanted| running.as_ref() == Some(wanted)) && !rooms.contains(&room) {
            rooms.push(room);
        }
    }
    Ok(rooms)
}

/// Every running dispatch of a room: a room can run several agents at once, and
/// a lowered access must stop each of them (KT-2103).
pub fn running_ids_for_discussion(conn: &Connection, discussion_id: &str) -> Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT id FROM agent_dispatch_jobs
         WHERE discussion_id = ?1 AND status = 'Running'
         ORDER BY created_at, id",
    )?;
    let ids = statement
        .query_map([discussion_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(ids)
}

pub fn find_active_for_discussion(
    conn: &Connection,
    discussion_id: &str,
) -> Result<Option<AgentDispatchJob>> {
    conn.query_row(
        &format!(
            "SELECT {JOB_COLUMNS} FROM agent_dispatch_jobs
             WHERE discussion_id = ?1 AND status IN ('Pending', 'Running')
             ORDER BY CASE status WHEN 'Running' THEN 0 ELSE 1 END,
                      created_at, id
             LIMIT 1"
        ),
        [discussion_id],
        map_job,
    )
    .optional()
    .map_err(Into::into)
}

pub fn enqueue(conn: &Connection, new: NewAgentDispatchJob<'_>) -> Result<AgentDispatchJob> {
    enqueue_with_connection(conn, new, None)
}

pub fn enqueue_with_connection(
    conn: &Connection,
    new: NewAgentDispatchJob<'_>,
    connection_id: Option<&str>,
) -> Result<AgentDispatchJob> {
    let now = Utc::now().to_rfc3339();
    let agent_json = new.agent_override.map(serde_json::to_string).transpose()?;
    let chain_json = serde_json::to_string(new.chain_prompt_ids)?;
    conn.execute(
        "INSERT INTO agent_dispatch_jobs
         (id, discussion_id, trigger_message_id, trigger_sort_order, dedupe_key,
          agent_override_json, chain_prompt_ids_json, batch_item, group_id,
          group_concurrency_limit, status, available_at, created_at, updated_at,
          connection_id)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'Pending', ?11, ?11, ?11, ?12)
         ON CONFLICT(dedupe_key) DO NOTHING",
        params![
            new.id,
            new.discussion_id,
            new.trigger_message_id,
            new.trigger_sort_order,
            new.dedupe_key,
            agent_json,
            chain_json,
            new.batch_item,
            new.group_id,
            new.group_concurrency_limit.map(i64::from),
            now,
            connection_id,
        ],
    )?;

    if let Some(job) = conn
        .query_row(
            &format!("SELECT {JOB_COLUMNS} FROM agent_dispatch_jobs WHERE dedupe_key = ?1"),
            [new.dedupe_key],
            map_job,
        )
        .optional()?
    {
        return Ok(job);
    }

    anyhow::bail!("dispatch enqueue did not persist or match its dedupe key")
}

/// Dedupe-key prefix of a live peer append's wake-up (`peer:{message}[:{agent}]`).
/// Only these jobs coalesce: every other scheme names a job some caller binds
/// to (an execution's worker dispatch, a resume completion, a human turn).
const PEER_DISPATCH_KEY_PREFIX: &str = "peer:";

/// Enqueue a wake-up for a room agent, folding it into the wake-up already
/// waiting for that same agent when there is one (KT-1539).
///
/// A job is one *turn*, and a turn reads the whole room when it runs, not just
/// the message that queued it. Jobs of one room run strictly one after the
/// other, so three events landing in a burst used to queue three jobs and give
/// three near-identical replies, one after another. A `Pending` peer job that
/// has not run yet will see every message posted before it is claimed, so a
/// further wake-up for the same responder adds nothing and is absorbed: nothing
/// is lost, and the turn runs once.
///
/// While a turn is `Running`, it is not a candidate (it has already read the
/// room), so the first event of that window queues exactly one follow-up and
/// the rest of the window folds into it.
///
/// A replay of the same `dedupe_key` still returns its own job unchanged.
pub(crate) fn enqueue_coalescing_peer_wake(
    conn: &Connection,
    new: NewAgentDispatchJob<'_>,
    connection_id: Option<&str>,
) -> Result<AgentDispatchJob> {
    let coalescible = new.dedupe_key.starts_with(PEER_DISPATCH_KEY_PREFIX)
        && new.chain_prompt_ids.is_empty()
        && new.batch_item.is_none()
        && new.group_id.is_none();
    if coalescible {
        let own: Option<AgentDispatchJob> = conn
            .query_row(
                &format!("SELECT {JOB_COLUMNS} FROM agent_dispatch_jobs WHERE dedupe_key = ?1"),
                [new.dedupe_key],
                map_job,
            )
            .optional()?;
        if let Some(own) = own {
            return Ok(own);
        }
        let agent_json = new.agent_override.map(serde_json::to_string).transpose()?;
        let waiting: Option<AgentDispatchJob> = conn
            .query_row(
                &format!(
                    "SELECT {JOB_COLUMNS} FROM agent_dispatch_jobs
                     WHERE discussion_id = ?1
                       AND status = 'Pending'
                       AND attempts < ?2
                       AND dedupe_key LIKE '{PEER_DISPATCH_KEY_PREFIX}%'
                       AND chain_prompt_ids_json = '[]'
                       AND batch_item IS NULL
                       AND group_id IS NULL
                       AND agent_override_json IS ?3
                       AND connection_id IS ?4
                     ORDER BY created_at, rowid
                     LIMIT 1"
                ),
                params![
                    new.discussion_id,
                    i64::from(MAX_DISPATCH_ATTEMPTS),
                    agent_json,
                    connection_id
                ],
                map_job,
            )
            .optional()?;
        if let Some(waiting) = waiting {
            return Ok(waiting);
        }
    }
    enqueue_with_connection(conn, new, connection_id)
}

pub struct NewLatestUserDispatch<'a> {
    pub id: &'a str,
    pub discussion_id: &'a str,
    pub dedupe_key: &'a str,
    pub agent_override: Option<&'a AgentType>,
    pub chain_prompt_ids: &'a [String],
    pub batch_item: Option<&'a str>,
    pub group_id: Option<&'a str>,
    pub group_concurrency_limit: Option<u32>,
}

pub fn enqueue_for_latest_user(
    conn: &Connection,
    new: NewLatestUserDispatch<'_>,
) -> Result<AgentDispatchJob> {
    enqueue_for_latest_user_with_connection(conn, new, None)
}

pub(crate) fn enqueue_for_latest_user_with_connection(
    conn: &Connection,
    new: NewLatestUserDispatch<'_>,
    connection_id: Option<&str>,
) -> Result<AgentDispatchJob> {
    let trigger = conn
        .query_row(
            "SELECT id, sort_order FROM messages
             WHERE discussion_id = ?1 AND role = 'User' AND channel = 'main'
             ORDER BY sort_order DESC LIMIT 1",
            [new.discussion_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?
        .context("cannot dispatch a discussion without a user message")?;
    enqueue_with_connection(
        conn,
        NewAgentDispatchJob {
            id: new.id,
            discussion_id: new.discussion_id,
            trigger_message_id: &trigger.0,
            trigger_sort_order: trigger.1,
            dedupe_key: new.dedupe_key,
            agent_override: new.agent_override,
            chain_prompt_ids: new.chain_prompt_ids,
            batch_item: new.batch_item,
            group_id: new.group_id,
            group_concurrency_limit: new.group_concurrency_limit,
        },
        connection_id,
    )
}

/// Enqueue an explicit human retry of one failed target. The original trigger
/// and agent override are copied verbatim, so a three-agent turn retries only
/// the provider named by its error card. The caller-scoped dedupe key makes a
/// double-click or transport replay harmless.
pub fn enqueue_retry(
    conn: &Connection,
    discussion_id: &str,
    failed_dispatch_id: &str,
    idempotency_key: &str,
    new_id: &str,
) -> Result<(AgentDispatchJob, bool)> {
    let failed = get(conn, failed_dispatch_id)?.context("failed dispatch not found")?;
    anyhow::ensure!(
        failed.discussion_id == discussion_id,
        "failed dispatch belongs to another discussion"
    );
    anyhow::ensure!(
        failed.status == DispatchStatus::Failed,
        "dispatch is not failed"
    );
    anyhow::ensure!(
        failed.group_id.is_none(),
        "workflow dispatch retry is not supported here"
    );
    // A primary-agent dispatch stores no override because it normally follows
    // `Discussion.agent`. The attributed System error freezes who actually
    // failed; use it so changing the discussion agent before clicking Retry
    // cannot silently redirect the retry to a different provider.
    let failed_agent = match failed.agent_override.clone() {
        Some(agent) => Some(agent),
        None => conn
            .query_row(
                "SELECT agent_type FROM messages
                 WHERE agent_dispatch_job_id = ?1 AND role = 'System'
                 ORDER BY sort_order DESC LIMIT 1",
                [failed_dispatch_id],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
            .map(|value| super::agent_values::parse_agent_type(&value))
            .transpose()?,
    };
    let dedupe_key = format!("retry:{failed_dispatch_id}:{idempotency_key}");
    let existed = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_dispatch_jobs WHERE dedupe_key = ?1)",
        [&dedupe_key],
        |row| row.get::<_, bool>(0),
    )?;
    let failed_connection_id = failed.connection_id.clone();
    let job = enqueue_with_connection(
        conn,
        NewAgentDispatchJob {
            id: new_id,
            discussion_id,
            trigger_message_id: &failed.trigger_message_id,
            trigger_sort_order: failed.trigger_sort_order,
            dedupe_key: &dedupe_key,
            agent_override: failed_agent.as_ref(),
            // Advancing a chain moves the trigger to its next prompt. The
            // retry starts at that trigger and must not run earlier links again.
            chain_prompt_ids: failed
                .chain_prompt_ids
                .get(failed.next_chain_index..)
                .unwrap_or_default(),
            batch_item: failed.batch_item.as_deref(),
            group_id: None,
            group_concurrency_limit: None,
        },
        failed_connection_id.as_deref(),
    )?;
    Ok((job, existed))
}

pub fn mark_error_retried(conn: &Connection, failed_dispatch_id: &str) -> Result<()> {
    let row = conn
        .query_row(
            "SELECT id, content FROM messages
             WHERE agent_dispatch_job_id = ?1 AND role = 'System'
             ORDER BY sort_order DESC LIMIT 1",
            [failed_dispatch_id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((message_id, content)) = row else {
        return Ok(());
    };
    let Some(payload) = content.strip_prefix("[kronn:agent-error]\n") else {
        return Ok(());
    };
    let mut value: serde_json::Value = serde_json::from_str(payload)?;
    value["retried"] = serde_json::Value::Bool(true);
    conn.execute(
        "UPDATE messages SET content = ?2 WHERE id = ?1",
        params![message_id, format!("[kronn:agent-error]\n{value}")],
    )?;
    Ok(())
}

/// One discussion runs one job at a time, so its jobs are served in turn order
/// (trigger, then creation) rather than by whichever claim wins a race. An
/// older job still waiting on a backoff holds its place; an exhausted one does
/// not, since only the failure scan will ever take it.
fn older_runnable_in_discussion(alias: &str) -> String {
    format!(
        "EXISTS (
             SELECT 1 FROM agent_dispatch_jobs AS older
             WHERE older.discussion_id = {alias}.discussion_id
               AND older.id <> {alias}.id
               AND older.status = 'Pending'
               AND older.attempts < {MAX_DISPATCH_ATTEMPTS}
               AND (older.trigger_sort_order, older.created_at, older.rowid)
                   < ({alias}.trigger_sort_order, {alias}.created_at, {alias}.rowid)
         )"
    )
}

/// KT-1771. The server issues this key for a checked delivery. This is
/// scheduling metadata only, never evidence of a passing check.
pub const VERIFY_PREFIX: &str = "orch-verify:";

fn queue_class(alias: &str) -> String {
    format!("CASE WHEN {alias}.dedupe_key GLOB '{VERIFY_PREFIX}*' THEN 0 ELSE 1 END")
}

fn ahead_of(waiting: &str, job: &str) -> String {
    let order = |alias: &str| {
        format!(
            "({}, {alias}.created_at, {alias}.rowid)",
            queue_class(alias)
        )
    };
    format!("{} < {}", order(waiting), order(job))
}

/// Due `Pending` jobs, checked deliveries first then FIFO. Local task
/// workers and every other job are windowed apart: `limit` of each. Task
/// workers waiting on the KT-1632 cap stay `Pending` and are re-tried every scan,
/// so one shared window would let a long queue of them hide the reviews and
/// ordinary turns created after it — which the cap must never hold back.
pub fn list_runnable_ids(conn: &Connection, limit: usize) -> Result<Vec<String>> {
    list_runnable_ids_holding(conn, limit, &[])
}

/// [`list_runnable_ids`], leaving out the worker dispatch of each live execution
/// whose agent is in `held_agents` (KT-1777: its provider is unreachable). Room
/// turns, workflow steps, other agents' workers and the resume of an execution
/// parked for an outage stay runnable.
pub fn list_runnable_ids_holding(
    conn: &Connection,
    limit: usize,
    held_agents: &[String],
) -> Result<Vec<String>> {
    let older = older_runnable_in_discussion("candidate");
    let task_worker = local_task_worker_job("candidate");
    let held = held_task_worker_dispatch("candidate", "?4");
    let class = queue_class("candidate");
    let mut statement = conn.prepare(&format!(
        "SELECT id FROM (
             SELECT candidate.id AS id, candidate.created_at AS created_at,
                    candidate.rowid AS seq, {class} AS queue_class,
                    ROW_NUMBER() OVER (
                        PARTITION BY {task_worker}
                        ORDER BY {class}, candidate.created_at, candidate.rowid
                    ) AS place
             FROM agent_dispatch_jobs AS candidate
             JOIN discussions AS discussion ON discussion.id = candidate.discussion_id
             WHERE candidate.status = 'Pending'
               AND candidate.available_at <= ?1
               AND (
                   (discussion.no_agent = 0 AND candidate.attempts < ?2)
                   OR discussion.no_agent = 1
                   OR EXISTS (
                       SELECT 1 FROM task_executions AS owner
                       WHERE owner.sub_discussion_id = candidate.discussion_id
                         AND owner.worker_target_kind = 'cli'
                   )
               )
               AND NOT {older}
               AND NOT {held}
         )
         WHERE place <= ?3
         ORDER BY queue_class, created_at, seq",
    ))?;
    let rows = statement.query_map(
        params![
            Utc::now().to_rfc3339(),
            i64::from(MAX_DISPATCH_ATTEMPTS),
            limit.max(1) as i64,
            serde_json::to_string(held_agents)?
        ],
        |row| row.get::<_, String>(0),
    )?;
    Ok(rows.filter_map(|row| row.ok()).collect())
}

/// SQL predicate: the job at `alias` is the worker dispatch of a live execution
/// whose agent is in the JSON array `agents` (KT-1777: its provider is
/// unreachable). The resume of an execution parked for an outage is never held.
fn held_task_worker_dispatch(alias: &str, agents: &str) -> String {
    format!(
        "EXISTS (
             SELECT 1 FROM task_executions AS held_owner
             WHERE held_owner.dispatch_job_id = {alias}.id
               AND held_owner.sub_discussion_id = {alias}.discussion_id
               AND held_owner.worker_target_kind IS NOT 'cli'
               AND held_owner.status IN ('Provisioning', 'Working')
               AND held_owner.worker_agent_type IN (SELECT value FROM json_each({agents}))
               AND NOT EXISTS (
                   SELECT 1 FROM task_execution_recovery AS held_recovery
                   WHERE held_recovery.task_execution_id = held_owner.id
                     AND held_recovery.recovery_reason LIKE 'network_outage%'
               )
         )"
    )
}

/// KT-1777 — moves the held worker dispatches of `held_agents` that are due
/// before `due_before` out of the due window until `until`. The claim then
/// neither takes them nor counts them as older task workers waiting, which
/// would refuse every younger worker behind them (other agents, the resumes of
/// parked executions). Returns how many moved.
pub fn defer_held_task_worker_dispatches(
    conn: &Connection,
    held_agents: &[String],
    due_before: DateTime<Utc>,
    until: DateTime<Utc>,
) -> Result<usize> {
    if held_agents.is_empty() {
        return Ok(0);
    }
    let held = held_task_worker_dispatch("candidate", "?3");
    Ok(conn.execute(
        &format!(
            "UPDATE agent_dispatch_jobs AS candidate
             SET available_at = ?2
             WHERE candidate.status = 'Pending'
               AND candidate.available_at < ?1
               AND {held}"
        ),
        params![
            due_before.to_rfc3339(),
            until.to_rfc3339(),
            serde_json::to_string(held_agents)?
        ],
    )?)
}

pub fn list_exhausted_ids(conn: &Connection, limit: usize) -> Result<Vec<String>> {
    let mut statement = conn.prepare(
        "SELECT candidate.id
         FROM agent_dispatch_jobs AS candidate
         JOIN discussions AS discussion ON discussion.id = candidate.discussion_id
         WHERE candidate.status = 'Pending'
           AND candidate.available_at <= ?1
           AND candidate.attempts >= ?2
           AND discussion.no_agent = 0
           AND NOT EXISTS (
               SELECT 1 FROM task_executions AS owner
               WHERE owner.sub_discussion_id = candidate.discussion_id
                 AND owner.worker_target_kind = 'cli'
           )
         ORDER BY candidate.created_at, candidate.id LIMIT ?3",
    )?;
    let rows = statement.query_map(
        params![
            Utc::now().to_rfc3339(),
            i64::from(MAX_DISPATCH_ATTEMPTS),
            limit.max(1) as i64
        ],
        |row| row.get::<_, String>(0),
    )?;
    Ok(rows.filter_map(|row| row.ok()).collect())
}

/// The agent a job will actually run as: its own override when the batch item
/// carries one, the discussion's agent otherwise. Written once here so the two
/// places that compare families can never drift apart.
const EFFECTIVE_AGENT: &str = "COALESCE(
    json_extract(%T%.agent_override_json, '$'),
    (SELECT agent FROM discussions WHERE id = %T%.discussion_id)
)";

/// The local CLI agents both lists below share: one source, so a CLI added here
/// is seen by the machine-wide pool and by the task-worker cap alike.
macro_rules! local_cli_agents {
    () => {
        "'ClaudeCode','Codex','GeminiCli','Kiro','Vibe','CopilotCli'"
    };
}

/// Providers that consume the machine-wide local pool (`__local_global`): the
/// local CLIs plus Ollama. Remote HTTP routes are intentionally absent: their
/// capacity belongs to the remote service. OpenCode is not in this pool, as it
/// never was; the task-worker list below differs on purpose.
const LOCAL_AGENT_SQL_LIST: &str = concat!(local_cli_agents!(), ",'Ollama'");

fn effective_agent(alias: &str) -> String {
    EFFECTIVE_AGENT.replace("%T%", alias)
}

/// KT-1632 — reserved admission key of the limits map: how many local task
/// workers may be `Running` at once. Like `__local_global` it is not an agent.
pub const TASK_WORKER_LIMIT_KEY: &str = "__task_workers";

/// Prefix of the `progress_detail` a refused task-worker claim leaves on its
/// still-`Pending` job (`task_worker_limit:<running>/<cap>`): the durable,
/// restart-proof reason a queued execution reports.
pub const TASK_WORKER_QUEUED_DETAIL_PREFIX: &str = "task_worker_limit:";

/// What a task worker runs as when it is a local process: the shared local
/// CLIs plus OpenCode, which spawns builds like any of them. Ollama and the HTTP
/// routes are absent on purpose: their capacity is not this machine's builds,
/// so a cap on local workers must never hold them back. This is why it differs
/// from `LOCAL_AGENT_SQL_LIST` (Ollama in, OpenCode out, as before KT-1632).
const LOCAL_TASK_WORKER_SQL_LIST: &str = concat!(local_cli_agents!(), ",'OpenCode'");

/// SQL predicate: the job at `alias` is the dispatch of a local task worker —
/// the turn of an execution's own sub-discussion, run by a local CLI agent.
/// A joined CLI worker never has a dispatch job, so `cli` owners are excluded
/// only to keep the definition exact.
fn local_task_worker_job(alias: &str) -> String {
    format!(
        "(EXISTS (
              SELECT 1 FROM task_executions AS worker_owner
              WHERE worker_owner.sub_discussion_id = {alias}.discussion_id
                AND worker_owner.worker_target_kind IS NOT 'cli'
          )
          AND ({agent}) IN ({agents}))",
        agent = effective_agent(alias),
        agents = LOCAL_TASK_WORKER_SQL_LIST,
    )
}

/// SQL predicate: the job at `alias` is a local task worker that is waiting for
/// a slot — `Pending`, due (`?2` now), within its attempt budget (`?3`) and in a
/// room an agent answers. One definition for the claim, the queue position and
/// the reason, so they can never disagree on who is in line.
fn waiting_task_worker(alias: &str) -> String {
    format!(
        "({alias}.status = 'Pending'
          AND {alias}.available_at <= ?2
          AND {alias}.attempts < ?3
          AND EXISTS (
              SELECT 1 FROM discussions AS {alias}_room
              WHERE {alias}_room.id = {alias}.discussion_id
                AND {alias}_room.no_agent = 0
          )
          AND {worker})",
        worker = local_task_worker_job(alias),
    )
}

/// SQL predicate (`?2` now, `?3` the attempt budget, `?4` the limits): every
/// admission condition of a claim on the job at `alias` except the task-worker
/// cap — no joined CLI owner, nothing else running in its room, no older job
/// ahead in the room, its group limit, its agent's cap and the local pool.
/// The claim applies it to its candidate; the queue applies it to the older
/// jobs, so a job that could not start right now never holds a free slot.
fn admissible_apart_from_task_cap(alias: &str) -> String {
    let agent = effective_agent(alias);
    let family_agent = effective_agent("family");
    let local_family_agent = effective_agent("local_family");
    let older = older_runnable_in_discussion(alias);
    format!(
        "(EXISTS (
              SELECT 1 FROM discussions AS {alias}_discussion
              WHERE {alias}_discussion.id = {alias}.discussion_id
                AND {alias}_discussion.no_agent = 0
          )
          AND NOT EXISTS (
              SELECT 1 FROM task_executions AS owner
              WHERE owner.sub_discussion_id = {alias}.discussion_id
                AND owner.worker_target_kind = 'cli'
          )
          AND NOT EXISTS (
              SELECT 1 FROM agent_dispatch_jobs AS same_discussion
              WHERE same_discussion.discussion_id = {alias}.discussion_id
                AND same_discussion.status = 'Running'
          )
          AND NOT {older}
          AND (
              {alias}.group_id IS NULL
              OR {alias}.group_concurrency_limit IS NULL
              OR (
                  SELECT COUNT(*) FROM agent_dispatch_jobs AS running
                  WHERE running.group_id = {alias}.group_id
                    AND running.status = 'Running'
              ) < {alias}.group_concurrency_limit
          )
          AND (
              ?4 IS NULL
              OR json_extract(?4, '$.' || ({agent})) IS NULL
              OR (
                  SELECT COUNT(*) FROM agent_dispatch_jobs AS family
                  WHERE family.status = 'Running'
                    AND ({family_agent}) = ({agent})
              ) < json_extract(?4, '$.' || ({agent}))
          )
          AND (
              ?4 IS NULL
              OR json_extract(?4, '$.__local_global') IS NULL
              OR ({agent}) NOT IN ({local_agents})
              OR (
                  SELECT COUNT(*) FROM agent_dispatch_jobs AS local_family
                  WHERE local_family.status = 'Running'
                    AND ({local_family_agent}) IN ({local_agents})
              ) < json_extract(?4, '$.__local_global')
          ))",
        local_agents = LOCAL_AGENT_SQL_LIST,
    )
}

/// SQL predicate (`candidate` is the job being claimed): no older local task
/// worker is waiting that could actually take a slot right now. The scanner
/// races one claim per `Pending` job, so without this the slot would go to
/// whichever claim wins, not to the first launch. An older job that would not be
/// admitted anyway (its agent's or group's cap, a job ahead of it in its room,
/// a backoff) does not count, or one blocked job would starve every other.
fn no_older_task_worker_waiting() -> String {
    let waiting = waiting_task_worker("waiting");
    let admissible = admissible_apart_from_task_cap("waiting");
    let ahead = ahead_of("waiting", "candidate");
    format!(
        "NOT EXISTS (
             SELECT 1 FROM agent_dispatch_jobs AS waiting
             WHERE {waiting}
               AND {ahead}
               AND {admissible}
         )"
    )
}

/// Local task workers `Running` now (claimed, whether or not the runtime has
/// started yet).
pub fn running_task_workers(conn: &Connection) -> Result<i64> {
    conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM agent_dispatch_jobs AS running
             WHERE running.status = 'Running' AND {}",
            local_task_worker_job("running")
        ),
        [],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

/// Leave the reason a task worker is waiting on its job: the cap is full. Only
/// written when the cap itself holds the job — it is a due local task worker
/// that every other admission condition lets through — and only when the text
/// changes, so the scanner re-trying a held job every few milliseconds does not
/// write each time. A reason the cap left on a job that something else now holds
/// back is removed rather than left wrong.
fn note_task_worker_queued(conn: &Connection, id: &str, limits: Option<&str>) -> Result<()> {
    let Some(cap) = limits
        .and_then(|limits| serde_json::from_str::<serde_json::Value>(limits).ok())
        .and_then(|limits| limits.get(TASK_WORKER_LIMIT_KEY).and_then(|v| v.as_i64()))
    else {
        return Ok(());
    };
    let held_by_the_cap_alone = conn.query_row(
        &format!(
            "SELECT EXISTS(
                 SELECT 1 FROM agent_dispatch_jobs AS candidate
                 WHERE candidate.id = ?1 AND {} AND {}
             )",
            waiting_task_worker("candidate"),
            admissible_apart_from_task_cap("candidate"),
        ),
        params![
            id,
            Utc::now().to_rfc3339(),
            i64::from(MAX_DISPATCH_ATTEMPTS),
            limits
        ],
        |row| row.get::<_, bool>(0),
    )?;
    if !held_by_the_cap_alone {
        conn.execute(
            "UPDATE agent_dispatch_jobs
             SET progress_phase = NULL, progress_detail = NULL
             WHERE id = ?1 AND status = 'Pending' AND progress_phase = 'queued'
               AND substr(progress_detail, 1, length(?2)) = ?2",
            params![id, TASK_WORKER_QUEUED_DETAIL_PREFIX],
        )?;
        return Ok(());
    }
    let running = running_task_workers(conn)?;
    if running < cap {
        return Ok(());
    }
    let detail = format!("{TASK_WORKER_QUEUED_DETAIL_PREFIX}{running}/{cap}");
    conn.execute(
        "UPDATE agent_dispatch_jobs
         SET progress_phase = 'queued', progress_detail = ?2
         WHERE id = ?1 AND status = 'Pending'
           AND (progress_phase IS NOT 'queued' OR progress_detail IS NOT ?2)",
        params![id, detail],
    )?;
    Ok(())
}

/// The same priority and FIFO order used for admission. A running job or
/// a job in backoff has no place. Only waiting peers count ahead of it.
pub fn task_worker_queue_position(conn: &Connection, id: &str) -> Result<Option<u32>> {
    conn.query_row(
        &format!(
            "SELECT 1 + (SELECT COUNT(*) FROM agent_dispatch_jobs AS waiting
                         WHERE {waiting} AND {ahead})
             FROM agent_dispatch_jobs AS candidate
             WHERE candidate.id = ?1 AND {eligible}",
            waiting = waiting_task_worker("waiting"),
            ahead = ahead_of("waiting", "candidate"),
            eligible = waiting_task_worker("candidate"),
        ),
        params![
            id,
            Utc::now().to_rfc3339(),
            i64::from(MAX_DISPATCH_ATTEMPTS)
        ],
        |row| row.get(0),
    )
    .optional()
    .map_err(Into::into)
}

/// KT-1758 — a quota fallback's dispatch that has been `Pending` for a while,
/// with what the room needs to say why. Read, never written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WaitingFallbackDispatch {
    pub dispatch_id: String,
    pub execution_id: String,
    pub parent_discussion_id: String,
    /// The provider the fallback moved to, in the `agent_type_to_db` form.
    pub provider: String,
    pub waiting_since: DateTime<Utc>,
    /// A backoff in the future: the dispatch is deliberately not due yet.
    pub available_at: DateTime<Utc>,
    pub progress_detail: Option<String>,
    pub last_error: Option<String>,
    /// `Running` dispatches of that same provider (its per-agent cap counts them).
    pub provider_running: i64,
    /// Local task workers `Running` (the `__task_workers` cap counts them).
    pub task_workers_running: i64,
    /// Local task workers waiting ahead of this one, in launch order.
    pub waiting_ahead: i64,
}

/// Dispatches of an execution a quota fallback moved to another provider that
/// have been `Pending` since before `waiting_since`, oldest first. These are the
/// ones that were supposed to start within seconds: the room is told why they
/// did not (see `api::orchestration::notify_waiting_fallback_dispatches`).
pub fn list_waiting_fallback_dispatches(
    conn: &Connection,
    waiting_since: DateTime<Utc>,
) -> Result<Vec<WaitingFallbackDispatch>> {
    let provider = effective_agent("job");
    let family = effective_agent("family");
    let task_worker = local_task_worker_job("running");
    let waiting = waiting_task_worker("ahead");
    let ahead = ahead_of("ahead", "job");
    let mut statement = conn.prepare(&format!(
        "SELECT job.id, execution.id, execution.parent_discussion_id,
                execution.worker_agent_type, CASE WHEN job.last_error = 'transient_upstream_error' OR job.last_error LIKE 'rate_limit_wait%'
                     THEN MAX(job.created_at, job.available_at) ELSE job.created_at END, job.available_at,
                job.progress_detail, job.last_error,
                (SELECT COUNT(*) FROM agent_dispatch_jobs AS family
                 WHERE family.status = 'Running' AND ({family}) = ({provider})),
                (SELECT COUNT(*) FROM agent_dispatch_jobs AS running
                 WHERE running.status = 'Running' AND {task_worker}),
                (SELECT COUNT(*) FROM agent_dispatch_jobs AS ahead
                 WHERE ahead.id <> job.id
                   AND {ahead}
                   AND {waiting})
         FROM agent_dispatch_jobs AS job
         JOIN task_executions AS execution ON execution.dispatch_job_id = job.id
         JOIN task_execution_quota_origin AS origin
              ON origin.task_execution_id = execution.id
         WHERE job.status = 'Pending'
           AND (CASE WHEN job.last_error = 'transient_upstream_error' OR job.last_error LIKE 'rate_limit_wait%'
                     THEN MAX(job.created_at, job.available_at) ELSE job.created_at END) <= ?1
           AND execution.status = 'Working'
           AND COALESCE(execution.worker_target_kind, '') <> 'cli'
         ORDER BY job.created_at, job.rowid"
    ))?;
    let rows = statement.query_map(
        params![
            waiting_since.to_rfc3339(),
            Utc::now().to_rfc3339(),
            i64::from(MAX_DISPATCH_ATTEMPTS)
        ],
        |row| {
            Ok(WaitingFallbackDispatch {
                dispatch_id: row.get(0)?,
                execution_id: row.get(1)?,
                parent_discussion_id: row.get(2)?,
                provider: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                waiting_since: parse_dt(row.get(4)?),
                available_at: parse_dt(row.get(5)?),
                progress_detail: row.get(6)?,
                last_error: row.get(7)?,
                provider_running: row.get(8)?,
                task_workers_running: row.get(9)?,
                waiting_ahead: row.get(10)?,
            })
        },
    )?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}

pub fn claim(conn: &Connection, id: &str) -> Result<Option<AgentDispatchJob>> {
    claim_with_limits(conn, id, None)
}

/// `limits` is a JSON object mapping an agent name to how many of its runs may
/// be `Running` at once, e.g. `{"Ollama":1,"ClaudeCode":2}`. The reserved
/// `__local_global` key additionally caps the sum of Ollama plus every CLI.
/// An agent absent from the map is unlimited — that is how a remote HTTP
/// provider stays uncapped and outside the machine-local pool.
/// `None` disables the check entirely, which is what the in-transaction callers
/// want: they claim a job the scheduler already admitted.
pub fn claim_with_limits(
    conn: &Connection,
    id: &str,
    limits: Option<&str>,
) -> Result<Option<AgentDispatchJob>> {
    let now = Utc::now().to_rfc3339();
    let admissible = admissible_apart_from_task_cap("candidate");
    let candidate_task_worker = local_task_worker_job("candidate");
    let running_task_worker = local_task_worker_job("task_worker");
    let no_older_task_worker = no_older_task_worker_waiting();
    conn.query_row(
        &format!(
            "UPDATE agent_dispatch_jobs AS candidate
             SET status = 'Running',
                 attempts = attempts + 1,
                 turn_attempts = turn_attempts + 1,
                 claimed_at = ?2,
                 updated_at = ?2,
                 last_error = CASE
                     WHEN last_error LIKE '{RUNTIME_UNAVAILABLE_PREFIX}%' THEN last_error
                     ELSE NULL END,
                 progress_phase = CASE
                     WHEN progress_phase = 'queued'
                          AND substr(progress_detail, 1, length('{TASK_WORKER_QUEUED_DETAIL_PREFIX}'))
                              = '{TASK_WORKER_QUEUED_DETAIL_PREFIX}'
                     THEN NULL ELSE progress_phase END,
                 progress_detail = CASE
                     WHEN progress_phase = 'queued'
                          AND substr(progress_detail, 1, length('{TASK_WORKER_QUEUED_DETAIL_PREFIX}'))
                              = '{TASK_WORKER_QUEUED_DETAIL_PREFIX}'
                     THEN NULL ELSE progress_detail END
             WHERE id = ?1
               AND status = 'Pending'
               AND available_at <= ?2
               AND attempts < ?3
               AND {admissible}
               AND (
                    ?4 IS NULL
                    OR json_extract(?4, '$.' || '{TASK_WORKER_LIMIT_KEY}') IS NULL
                    OR NOT {candidate_task_worker}
                    OR (
                        (
                            SELECT COUNT(*)
                            FROM agent_dispatch_jobs AS task_worker
                            WHERE task_worker.status = 'Running'
                              AND {running_task_worker}
                        ) < json_extract(?4, '$.' || '{TASK_WORKER_LIMIT_KEY}')
                        AND {no_older_task_worker}
                    )
               )
             RETURNING {JOB_COLUMNS}"
        ),
        params![id, now, i64::from(MAX_DISPATCH_ATTEMPTS), limits],
        map_job,
    )
    .optional()
    .map_err(anyhow::Error::from)
    .and_then(|claimed| {
        if claimed.is_some() {
            // KT-1689 — the worker's turn starts here, not when it was queued:
            // the silent-worker clock restarts at the claim.
            let _ = super::execution_activity::note_dispatch_activity(conn, id);
            return Ok(claimed);
        }

        // KT-1632 — a task worker held back by the cap says so on its job.
        note_task_worker_queued(conn, id, limits)?;

        // A human can disable the native responder after a route decided to
        // enqueue but before this claim. Refuse the launch atomically above,
        // then retire that stale obligation so it cannot hot-loop forever.
        let cancelled = retire_job_without_native_authority(conn, id, false)?;
        if cancelled > 0 && !has_active_for_discussion_by_job(conn, id)? {
            conn.execute(
                "UPDATE discussions
                 SET awaiting_agent = 0
                 WHERE id = (
                     SELECT discussion_id FROM agent_dispatch_jobs WHERE id = ?1
                 )",
                [id],
            )?;
        }
        Ok(None)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentDispatchRestartRecovery {
    pub requeued: u64,
    pub cancelled_workflow_children: u64,
    /// Jobs retired because the room moved past the turn that triggered them.
    /// Counted separately from `requeued` so a restart that silently drops a
    /// turn is visible in the boot log rather than inferred later from an
    /// agent answering something nobody asked any more.
    pub superseded: u64,
    /// Jobs of a task execution that is already `Done` or `Cancelled`: nothing
    /// is left for them to do, so a restart does not start them again.
    pub finished_executions: u64,
}

pub fn recover_after_restart(conn: &Connection) -> Result<AgentDispatchRestartRecovery> {
    let now = Utc::now().to_rfc3339();
    let tx = conn.unchecked_transaction()?;
    // Workflow-owned batch groups have just been moved to Interrupted by the
    // boot reconcile. Replaying their child prompts would run outside the dead
    // parent's lifecycle (and may point at a worktree that no longer exists),
    // so retire BOTH Running and merely queued children fail-closed. Ordinary
    // discussion turns keep the historical restart retry semantics below.
    tx.execute(
        "UPDATE workflow_runs AS batch
            SET state = json_set(
                COALESCE(batch.state, '{}'),
                '$.dispatch_attempts', COALESCE((
                    SELECT SUM(dispatch.attempts)
                      FROM agent_dispatch_jobs dispatch
                     WHERE dispatch.group_id = batch.id
                ), 0),
                '$.redispatches', COALESCE((
                    SELECT SUM(MAX(dispatch.attempts - 1, 0))
                      FROM agent_dispatch_jobs dispatch
                     WHERE dispatch.group_id = batch.id
                ), 0),
                '$.restart_cancelled_children', COALESCE((
                    SELECT COUNT(*)
                      FROM agent_dispatch_jobs dispatch
                     WHERE dispatch.group_id = batch.id
                       AND dispatch.status IN ('Pending', 'Running')
                ), 0)
            )
          WHERE batch.run_type = 'batch'
            AND batch.status = 'Interrupted'
            AND EXISTS (
                SELECT 1 FROM workflow_runs parent
                 WHERE parent.id = batch.parent_run_id
                   AND parent.status = 'Interrupted'
            )",
        [],
    )?;
    let cancelled = tx.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Cancelled', completed_at = ?1, updated_at = ?1,
             claimed_at = NULL, agent_started_at = NULL,
             last_error = 'parent_workflow_interrupted'
         WHERE status IN ('Pending', 'Running')
           AND group_id IN (
               SELECT child.id
               FROM workflow_runs child
               JOIN workflow_runs parent ON parent.id = child.parent_run_id
               WHERE child.run_type = 'batch'
                 AND (child.status = 'Interrupted' OR parent.status = 'Interrupted')
           )",
        [&now],
    )?;
    tx.execute(
        "UPDATE discussions
            SET awaiting_agent = 0
          WHERE awaiting_agent = 1
            AND workflow_run_id IN (
                SELECT child.id
                FROM workflow_runs child
                JOIN workflow_runs parent ON parent.id = child.parent_run_id
                WHERE child.run_type = 'batch'
                  AND (child.status = 'Interrupted' OR parent.status = 'Interrupted')
            )",
        [],
    )?;
    // KT-333 — a restart used to re-serve every Running job as if it were new,
    // with no comparison to what the room had become. The measured episode:
    // trigger at sort_order 1540, the agent had already posted three partial
    // answers (1541-1543), and each restart handed it the same brief again
    // until the attempt budget ran out and the turn was lost outright. Both
    // outcomes are wrong, and neither was distinguishable from a normal retry.
    //
    // A turn is stale once the room has spoken past it. Retiring it costs the
    // request; re-serving it costs an answer to a question nobody is asking any
    // more, posted with the authority of a fresh reply — and someone has to
    // notice and undo it. The fail-closed treatment already applied to
    // interrupted workflow children above is the same judgement.
    // A sibling's reply is NOT the room speaking past the turn. Mention three
    // agents on one message and they share a trigger: the first to answer used
    // to condemn the other two at the next restart, because its reply is
    // "newer" than their trigger. They were answering the very same question.
    // So a newer message only retires a turn when it does not come from a job
    // triggered by that same message.
    // Nor does the job's own agent speaking mid-turn (KT-1151): a native runner
    // posting through MCP is still inside its turn. A stamped post is covered by
    // the sibling rule; an unstamped one is recognised as the job's agent with
    // no joined-CLI author.
    // KT-2261 — nor does any runtime wait notice, known by its id: it answers
    // nothing, and a sibling's is linked to no job the sibling rule can see.
    let own_agent = effective_agent("agent_dispatch_jobs");
    let superseded = tx.execute(
        &format!(
            "UPDATE agent_dispatch_jobs
         SET status = 'Cancelled', completed_at = ?1, updated_at = ?1,
             claimed_at = NULL, agent_started_at = NULL,
             last_error = 'superseded_by_newer_turns'
         WHERE status = 'Running'
           AND EXISTS (
               SELECT 1 FROM messages newer
                LEFT JOIN agent_dispatch_jobs sibling
                       ON sibling.id = newer.agent_dispatch_job_id
                WHERE newer.discussion_id = agent_dispatch_jobs.discussion_id
                  AND newer.sort_order > agent_dispatch_jobs.trigger_sort_order
                  AND substr(newer.id, 1, length('{RUNTIME_WAIT_NOTICE_PREFIX}'))
                      <> '{RUNTIME_WAIT_NOTICE_PREFIX}'
                  AND (
                        sibling.id IS NULL
                     OR sibling.trigger_message_id
                        IS NOT agent_dispatch_jobs.trigger_message_id
                  )
                  AND NOT COALESCE((
                        newer.role = 'Agent'
                    AND newer.agent_dispatch_job_id IS NULL
                    AND newer.agent_type = ({own_agent})
                    AND NOT EXISTS (
                        SELECT 1 FROM message_cli_authors author
                         WHERE author.message_id = newer.id
                    )
                  ), 0)
           )"
        ),
        [&now],
    )?;
    // Leaving `awaiting_agent` set would park the room on an answer that is
    // never coming: the job it was waiting for has just been retired. Same
    // release the workflow branch performs, for the same reason.
    tx.execute(
        "UPDATE discussions
            SET awaiting_agent = 0
          WHERE awaiting_agent = 1
            AND id IN (
                SELECT discussion_id FROM agent_dispatch_jobs
                 WHERE status = 'Cancelled'
                   AND last_error = 'superseded_by_newer_turns'
                   AND completed_at = ?1
            )",
        [&now],
    )?;
    let finished_executions = tx.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Cancelled', completed_at = ?1, updated_at = ?1,
             claimed_at = NULL, agent_started_at = NULL,
             last_error = 'execution_finished'
         WHERE status = 'Running'
           AND EXISTS (
               SELECT 1 FROM task_executions owner
                WHERE owner.dispatch_job_id = agent_dispatch_jobs.id
                  AND owner.status IN ('Done', 'Cancelled')
           )",
        [&now],
    )?;
    tx.execute(
        "UPDATE discussions
            SET awaiting_agent = 0
          WHERE awaiting_agent = 1
            AND id IN (
                SELECT discussion_id FROM agent_dispatch_jobs
                 WHERE status = 'Cancelled'
                   AND last_error = 'execution_finished'
                   AND completed_at = ?1
            )",
        [&now],
    )?;
    let requeued = tx.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Pending', claimed_at = NULL, agent_started_at = NULL,
             available_at = ?1, updated_at = ?1,
             last_error = 'backend_restarted'
         WHERE status = 'Running'",
        [&now],
    )?;
    tx.commit()?;
    Ok(AgentDispatchRestartRecovery {
        requeued: requeued as u64,
        cancelled_workflow_children: cancelled as u64,
        superseded: superseded as u64,
        finished_executions: finished_executions as u64,
    })
}

/// Compatibility wrapper for callers/tests interested only in ordinary
/// discussion jobs that remain retryable across a restart.
pub fn reset_running_after_restart(conn: &Connection) -> Result<u64> {
    Ok(recover_after_restart(conn)?.requeued)
}

/// Persist the boundary between queueing and real agent execution.
///
/// Returning `false` means cancellation or another terminal transition won
/// the race after claim; callers must then skip the provider invocation.
pub fn mark_agent_started(conn: &Connection, id: &str) -> Result<bool> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        "UPDATE agent_dispatch_jobs AS candidate
         SET agent_started_at = COALESCE(agent_started_at, ?2), updated_at = ?2,
             progress_phase = 'launching', progress_detail = NULL,
             last_progress_at = ?2
         WHERE id = ?1 AND status = 'Running'
           AND EXISTS (
               SELECT 1 FROM discussions AS discussion
               WHERE discussion.id = candidate.discussion_id AND discussion.no_agent = 0
           )
           AND NOT EXISTS (
               SELECT 1 FROM task_executions AS owner
               WHERE owner.sub_discussion_id = candidate.discussion_id
                 AND owner.worker_target_kind = 'cli'
           )",
        params![id, now],
    )?;
    if changed == 0 && retire_job_without_native_authority(conn, id, true)? > 0 {
        conn.execute(
            "UPDATE discussions SET awaiting_agent = 0
                 WHERE id = (SELECT discussion_id FROM agent_dispatch_jobs WHERE id = ?1)
                   AND NOT EXISTS (
                       SELECT 1 FROM agent_dispatch_jobs AS active
                       WHERE active.discussion_id = discussions.id
                         AND active.status IN ('Pending', 'Running')
                   )",
            [id],
        )?;
    }
    if changed > 0 {
        // KT-1689 — the agent really starts: the silent-worker clock starts too.
        let _ = super::execution_activity::note_dispatch_activity(conn, id);
    }
    Ok(changed > 0)
}

/// Persist a provider/tool boundary without interpreting silence as failure.
pub fn mark_progress(
    conn: &Connection,
    id: &str,
    phase: &str,
    detail: Option<&str>,
) -> Result<bool> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        "UPDATE agent_dispatch_jobs SET progress_phase = ?2, progress_detail = ?3,
             last_progress_at = ?4, updated_at = ?4
         WHERE id = ?1 AND status = 'Running'",
        params![id, phase, detail, now],
    )? > 0;
    if changed {
        // KT-1247 — a provider/tool boundary is worker activity: it pushes the
        // silent-worker clock of the execution this dispatch belongs to.
        let _ = super::execution_activity::note_dispatch_activity(conn, id);
    }
    Ok(changed)
}

pub fn mark_completed(conn: &Connection, id: &str) -> Result<bool> {
    set_terminal(conn, id, DispatchStatus::Completed, None)
}

pub fn mark_failed(conn: &Connection, id: &str, error: &str) -> Result<bool> {
    set_terminal(conn, id, DispatchStatus::Failed, Some(error))
}

pub fn mark_failed_with_kind(
    conn: &Connection,
    id: &str,
    error: &str,
    failure_kind: &str,
) -> Result<bool> {
    let now = Utc::now().to_rfc3339();
    Ok(conn.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Failed', completed_at = ?3, updated_at = ?3,
             last_error = ?2, failure_kind = ?4
         WHERE id = ?1 AND status IN ('Pending', 'Running')",
        params![id, error, now, failure_kind],
    )? > 0)
}

/// Claimed provider processes older than `before` whose cancel token vanished
/// are candidates for the crash watchdog. Callers still check the in-memory
/// registry immediately before transitioning to avoid killing a live run.
pub fn list_watchdog_candidates(
    conn: &Connection,
    before: DateTime<Utc>,
) -> Result<Vec<AgentDispatchJob>> {
    let mut statement = conn.prepare(&format!(
        "SELECT {JOB_COLUMNS} FROM agent_dispatch_jobs
         WHERE status = 'Running' AND agent_started_at IS NOT NULL
           AND agent_started_at <= ?1 AND failure_kind IS NULL
         ORDER BY agent_started_at, id LIMIT 64"
    ))?;
    let rows = statement.query_map([before.to_rfc3339()], map_job)?;
    rows.collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Into::into)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchdogTransition {
    Redispatched,
    Escalated,
    Unchanged,
}

pub fn apply_watchdog_stall(conn: &Connection, id: &str) -> Result<WatchdogTransition> {
    let now = Utc::now();
    let retry_at = (now + Duration::seconds(2)).to_rfc3339();
    let now = now.to_rfc3339();
    let retried = conn.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Pending', claimed_at = NULL, agent_started_at = NULL,
             available_at = ?2, watchdog_redispatches = 1,
             last_error = 'watchdog_stall_redispatch', updated_at = ?3
         WHERE id = ?1 AND status = 'Running' AND watchdog_redispatches = 0
           AND failure_kind IS NULL",
        params![id, retry_at, now],
    )?;
    if retried > 0 {
        return Ok(WatchdogTransition::Redispatched);
    }
    let escalated = conn.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Failed', completed_at = ?2, updated_at = ?2,
             last_error = 'watchdog_stall_after_redispatch',
             failure_kind = 'dispatch_stalled'
         WHERE id = ?1 AND status = 'Running' AND watchdog_redispatches = 1
           AND failure_kind IS NULL",
        params![id, now],
    )?;
    Ok(if escalated > 0 {
        WatchdogTransition::Escalated
    } else {
        WatchdogTransition::Unchanged
    })
}

/// KT-2118 — a dead dispatch whose processes Kronn cannot prove gone is
/// escalated, never requeued beside them.
pub fn escalate_watchdog_stall(conn: &Connection, id: &str) -> Result<WatchdogTransition> {
    let now = Utc::now().to_rfc3339();
    let escalated = conn.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Failed', completed_at = ?2, updated_at = ?2,
             last_error = 'watchdog_stall_processes_left',
             failure_kind = 'dispatch_stalled'
         WHERE id = ?1 AND status = 'Running' AND failure_kind IS NULL",
        params![id, now],
    )?;
    Ok(if escalated > 0 {
        WatchdogTransition::Escalated
    } else {
        WatchdogTransition::Unchanged
    })
}

fn set_terminal(
    conn: &Connection,
    id: &str,
    status: DispatchStatus,
    error: Option<&str>,
) -> Result<bool> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        "UPDATE agent_dispatch_jobs
         SET status = ?2, completed_at = ?3, updated_at = ?3, last_error = ?4
         WHERE id = ?1 AND status IN ('Pending', 'Running')",
        params![id, status.as_str(), now, error],
    )?;
    Ok(changed > 0)
}

pub fn retry_after(conn: &Connection, id: &str, delay_seconds: i64, error: &str) -> Result<bool> {
    let now = Utc::now();
    let available_at = (now + Duration::seconds(delay_seconds.max(0))).to_rfc3339();
    let changed = conn.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Pending', claimed_at = NULL, agent_started_at = NULL, available_at = ?2,
             updated_at = ?3, last_error = ?4
         WHERE id = ?1 AND status = 'Running'",
        params![id, available_at, now.to_rfc3339(), error],
    )?;
    Ok(changed > 0)
}

pub use super::agent_values::{
    parse_runtime_unavailable, runtime_unavailable_marker, RUNTIME_UNAVAILABLE_PREFIX,
    RUNTIME_WAIT_NOTICE_PREFIX,
};

/// Return a claimed job to the durable queue when its agent runtime could not
/// be started. Runtime availability is not an execution attempt: keep both
/// counters unchanged so the obligation can survive until the runtime comes
/// back (or the user explicitly cancels it).
pub fn defer_runtime_unavailable(
    conn: &Connection,
    id: &str,
    delay_seconds: i64,
    error: &str,
) -> Result<bool> {
    let now = Utc::now();
    let available_at = (now + Duration::seconds(delay_seconds.max(0))).to_rfc3339();
    let changed = conn.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Pending',
             attempts = MAX(attempts - 1, 0),
             turn_attempts = MAX(turn_attempts - 1, 0),
             claimed_at = NULL,
             agent_started_at = NULL,
             available_at = ?2,
             updated_at = ?3,
             last_error = ?4
         WHERE id = ?1 AND status = 'Running'",
        params![id, available_at, now.to_rfc3339(), error],
    )?;
    Ok(changed > 0)
}

pub fn release_unstarted_claim(conn: &Connection, id: &str, error: &str) -> Result<bool> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Pending',
             attempts = MAX(attempts - 1, 0),
             turn_attempts = MAX(turn_attempts - 1, 0),
             claimed_at = NULL,
             agent_started_at = NULL,
             available_at = ?2,
             updated_at = ?2,
             last_error = ?3
         WHERE id = ?1 AND status = 'Running'",
        params![id, now, error],
    )?;
    Ok(changed > 0)
}

/// KT-1758 — a dispatch that must run now: a quota fallback's. Its start is the
/// whole point of the move, and no hold of the provider it left (the reset the
/// refusal announced) may stand between it and a free slot — the hold applies to
/// the agent that is held, which this dispatch is not. Only ever brings
/// `available_at` forward, and only for a `Pending` job that has not run yet, so
/// a backoff the dispatch earned by itself is never undone.
pub fn make_available_now(conn: &Connection, id: &str) -> Result<bool> {
    let now = Utc::now().to_rfc3339();
    Ok(conn.execute(
        "UPDATE agent_dispatch_jobs SET available_at = ?2, updated_at = ?2
         WHERE id = ?1 AND status = 'Pending' AND attempts = 0 AND available_at > ?2",
        params![id, now],
    )? > 0)
}

/// KT-1758 — what a cancellation leaves in `last_error`. It used to overwrite
/// it with `cancelled`, so the reason a dispatch had been waiting (a deferred
/// start, an audit hold, a retry) was gone when someone looked for it. The
/// previous reason is kept: `cancelled (was: <reason>)`, or plain `cancelled`
/// when there was none.
const CANCELLED_KEEPING_LAST_ERROR: &str = "CASE
    WHEN last_error IS NULL OR last_error = '' OR last_error = 'cancelled' THEN 'cancelled'
    WHEN substr(last_error, 1, 9) = 'cancelled' THEN last_error
    ELSE 'cancelled (was: ' || last_error || ')'
END";

pub fn cancel_for_discussion(conn: &Connection, discussion_id: &str) -> Result<u64> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        &format!(
            "UPDATE agent_dispatch_jobs
         SET status = 'Cancelled', completed_at = ?2, updated_at = ?2,
             last_error = {CANCELLED_KEEPING_LAST_ERROR}
         WHERE id = (
             SELECT id FROM agent_dispatch_jobs
             WHERE discussion_id = ?1 AND status IN ('Pending', 'Running')
             ORDER BY CASE status WHEN 'Running' THEN 0 ELSE 1 END,
                      created_at, id
             LIMIT 1
         )"
        ),
        params![discussion_id, now],
    )?;
    Ok(changed as u64)
}

/// Cancel one exact durable response without touching sibling jobs queued for
/// the same discussion. The discussion id is part of the predicate so an id
/// copied from another room cannot be used as a cross-room cancellation
/// handle.
pub fn cancel_for_discussion_by_id(
    conn: &Connection,
    discussion_id: &str,
    dispatch_id: &str,
) -> Result<bool> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        &format!(
            "UPDATE agent_dispatch_jobs
         SET status = 'Cancelled', completed_at = ?3, updated_at = ?3,
             last_error = {CANCELLED_KEEPING_LAST_ERROR}
         WHERE id = ?2 AND discussion_id = ?1
           AND status IN ('Pending', 'Running')"
        ),
        params![discussion_id, dispatch_id, now],
    )?;
    Ok(changed > 0)
}

/// Cancel every queued native response for a discussion. Running work is left
/// alone: the no-agent toggle prevents future claims, but does not pretend an
/// already-started process was stopped.
pub fn cancel_pending_for_discussion(conn: &Connection, discussion_id: &str) -> Result<u64> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        "UPDATE agent_dispatch_jobs
         SET status = 'Cancelled', completed_at = ?2, updated_at = ?2,
             last_error = 'agent_disabled'
         WHERE discussion_id = ?1 AND status = 'Pending'",
        params![discussion_id, now],
    )?;
    Ok(changed as u64)
}

/// Retire stale native work without spending a provider attempt. The start
/// boundary can also retire a claimed job if ownership changed while it was
/// waiting for the global permit. Ordinary running work is otherwise untouched.
fn retire_job_without_native_authority(
    conn: &Connection,
    id: &str,
    include_running: bool,
) -> Result<u64> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(
        "UPDATE agent_dispatch_jobs AS candidate
         SET status = 'Cancelled', completed_at = ?2, updated_at = ?2,
             last_error = CASE WHEN EXISTS (
                 SELECT 1 FROM discussions AS discussion
                 WHERE discussion.id = candidate.discussion_id AND discussion.no_agent = 1
             ) THEN 'agent_disabled' ELSE 'cli_worker_owns_room' END
         WHERE id = ?1
           AND (status = 'Pending' OR (?3 AND status = 'Running'))
           AND (EXISTS (
               SELECT 1 FROM discussions AS discussion
               WHERE discussion.id = candidate.discussion_id
                 AND discussion.no_agent = 1
           ) OR EXISTS (
               SELECT 1 FROM task_executions AS owner
               WHERE owner.sub_discussion_id = candidate.discussion_id
                 AND owner.worker_target_kind = 'cli'
           ))",
        params![id, now, include_running],
    )?;
    Ok(changed as u64)
}

fn has_active_for_discussion_by_job(conn: &Connection, id: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(
             SELECT 1
             FROM agent_dispatch_jobs AS active
             WHERE active.discussion_id = (
                 SELECT discussion_id FROM agent_dispatch_jobs WHERE id = ?1
             )
               AND active.status IN ('Pending', 'Running')
         )",
        [id],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

/// Key prefix of a question one discussion asks an agent (KT-2685):
/// `agent-run:<asking discussion>:…`.
pub const ASKED_PREFIX: &str = "agent-run:";

/// Whether `discussion_id` is where an asked agent answers. Such an agent
/// starts no other one.
pub fn is_asked_room(conn: &Connection, discussion_id: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_dispatch_jobs
          WHERE discussion_id = ?1 AND substr(dedupe_key, 1, length(?2)) = ?2)",
        params![discussion_id, ASKED_PREFIX],
        |row| row.get(0),
    )?)
}

pub fn has_active_for_discussion(conn: &Connection, discussion_id: &str) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS(
             SELECT 1 FROM agent_dispatch_jobs
             WHERE discussion_id = ?1 AND status IN ('Pending', 'Running')
         )",
        [discussion_id],
        |row| row.get(0),
    )
    .map_err(Into::into)
}

pub fn latest_completed_agent_message(
    conn: &Connection,
    job: &AgentDispatchJob,
) -> Result<Option<(String, String, bool)>> {
    conn.query_row(
        "SELECT id, content, agent_run_succeeded FROM messages
         WHERE discussion_id = ?1
           AND role = 'Agent'
           AND sort_order > ?2
           AND recovered_partial = 0
           AND agent_run_succeeded IS NOT NULL
           AND agent_dispatch_job_id = ?3
         ORDER BY sort_order DESC LIMIT 1",
        params![job.discussion_id, job.trigger_sort_order, job.id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, bool>(2)?)),
    )
    .optional()
    .map_err(Into::into)
}

pub fn advance_chain_trigger(
    conn: &Connection,
    job_id: &str,
    message: &crate::models::DiscussionMessage,
) -> Result<bool> {
    let transaction = conn.unchecked_transaction()?;
    let job = get(&transaction, job_id)?.context("dispatch job not found")?;
    if job.status != DispatchStatus::Running {
        return Ok(false);
    }
    let sort_order =
        crate::db::discussions::insert_message(&transaction, &job.discussion_id, message)?;
    let now = Utc::now().to_rfc3339();
    let changed = transaction.execute(
        "UPDATE agent_dispatch_jobs
         SET trigger_message_id = ?2, trigger_sort_order = ?3,
             next_chain_index = next_chain_index + 1,
             status = 'Pending', turn_attempts = 0, claimed_at = NULL,
             agent_started_at = NULL,
             available_at = ?4, updated_at = ?4, last_error = NULL
         WHERE id = ?1 AND status = 'Running'",
        params![job_id, message.id, sort_order, now],
    )?;
    crate::db::discussions::set_awaiting_agent(&transaction, &job.discussion_id, true)?;
    transaction.commit()?;
    Ok(changed > 0)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::db::migrations;

    fn connection() -> Connection {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        migrations::run(&connection).unwrap();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('d1', 'Dispatch', ?1, ?1)",
                [&now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES ('u1', 'd1', 'User', 'go', ?1, 1, ?1)",
                [&now],
            )
            .unwrap();
        connection
            .execute(
                "UPDATE discussions SET next_message_seq = 2 WHERE id = 'd1'",
                [],
            )
            .unwrap();
        connection
    }

    fn enqueue_default(connection: &Connection, id: &str, dedupe_key: &str) -> AgentDispatchJob {
        enqueue_for_latest_user(
            connection,
            NewLatestUserDispatch {
                id,
                discussion_id: "d1",
                dedupe_key,
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap()
    }

    #[test]
    fn named_connection_survives_queue_claim_and_retry() {
        let connection = connection();
        connection
            .execute(
                "INSERT INTO external_api_connections
                 (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
                 VALUES ('router', 'OpenRouter', 'openrouter',
                         'https://openrouter.ai/api', 'conn-router', 'open_router')",
                [],
            )
            .unwrap();

        let queued = enqueue_for_latest_user_with_connection(
            &connection,
            NewLatestUserDispatch {
                id: "router-job",
                discussion_id: "d1",
                dedupe_key: "router-turn",
                agent_override: Some(&AgentType::Custom),
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
            Some("router"),
        )
        .unwrap();
        assert_eq!(queued.connection_id.as_deref(), Some("router"));
        let claimed = claim(&connection, &queued.id).unwrap().unwrap();
        assert_eq!(claimed.connection_id.as_deref(), Some("router"));
        mark_failed(&connection, &queued.id, "temporary refusal").unwrap();

        let (retry, existed) =
            enqueue_retry(&connection, "d1", &queued.id, "retry-once", "router-retry").unwrap();
        assert!(!existed);
        assert_eq!(retry.connection_id.as_deref(), Some("router"));
    }

    #[test]
    fn retry_refuses_unknown_persisted_system_agent_and_preserves_custom() {
        let connection = connection();
        let job = enqueue_default(&connection, "retry-source", "retry-source-key");
        mark_failed(&connection, &job.id, "temporary refusal").unwrap();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, agent_type, timestamp, sort_order,
                  received_at, agent_dispatch_job_id)
                 VALUES ('retry-system', 'd1', 'System', 'failed', ?1, ?2, 2, ?2, ?3)",
                params!["sensitive-unknown-agent", now, job.id],
            )
            .unwrap();

        let error = enqueue_retry(&connection, "d1", &job.id, "retry", "retry-key")
            .unwrap_err()
            .to_string();
        assert!(error.contains("unknown persisted agent type"));
        assert!(!error.contains("sensitive-unknown-agent"));

        connection
            .execute(
                "UPDATE messages SET agent_type = 'Custom' WHERE id = 'retry-system'",
                [],
            )
            .unwrap();
        let (retry, existed) =
            enqueue_retry(&connection, "d1", &job.id, "retry", "retry-key").unwrap();
        assert!(!existed);
        assert_eq!(retry.agent_override, Some(AgentType::Custom));
    }

    /// The room speaks past a running job, the way an agent's own partial
    /// answers did in the measured episode.
    fn room_moves_past(connection: &Connection, sort_order: i64, id: &str) {
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES (?1, 'd1', 'Agent', 'je reprends comme implémenteur…', ?2, ?3, ?2)",
                rusqlite::params![id, now, sort_order],
            )
            .unwrap();
    }

    #[test]
    fn a_restart_retires_a_job_the_room_has_already_moved_past() {
        // KT-333 — the exact shape of the incident: the job is claimed and
        // running, the agent posts partial answers, the backend restarts. The
        // old behaviour handed the same brief back as if it were new, again
        // and again, until the attempt budget ran out and the turn was lost.
        let connection = connection();
        let job = enqueue_default(&connection, "stale-job", "turn-1");
        claim(&connection, &job.id).unwrap().unwrap();
        mark_agent_started(&connection, &job.id).unwrap();
        connection
            .execute(
                "UPDATE discussions SET awaiting_agent = 1 WHERE id = 'd1'",
                [],
            )
            .unwrap();
        room_moves_past(&connection, 2, "partial-answer");

        let recovery = recover_after_restart(&connection).unwrap();

        assert_eq!(recovery.superseded, 1);
        assert_eq!(
            recovery.requeued, 0,
            "a stale job must not also be counted as retryable",
        );
        let stale = get(&connection, "stale-job").unwrap().unwrap();
        assert_eq!(stale.status, DispatchStatus::Cancelled);
        assert_eq!(
            stale.last_error.as_deref(),
            Some("superseded_by_newer_turns"),
            "the reason has to be readable later, not inferred from a silence",
        );
        // The room must not stay parked on an answer that is never coming.
        let awaiting: i64 = connection
            .query_row(
                "SELECT awaiting_agent FROM discussions WHERE id = 'd1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(awaiting, 0, "the discussion is released, not left waiting");
    }

    /// Mention three agents on one message and they share a trigger. The first
    /// to answer must not condemn the others at the next restart: its reply is
    /// newer than their trigger, but it answers the very same question.
    #[test]
    fn a_siblings_reply_does_not_retire_the_turn_it_shares() {
        let connection = connection();
        let jury = enqueue_default(&connection, "jury", "mention:u1:Custom");
        let candidate = enqueue_default(&connection, "candidate", "mention:u1:ClaudeCode");
        assert_eq!(
            jury.trigger_message_id, candidate.trigger_message_id,
            "both were mentioned on the same message",
        );
        // Only one job runs per discussion at a time, so siblings are served in
        // turn: the jury runs, answers, and only then does the candidate start.
        claim(&connection, "jury").unwrap().unwrap();
        mark_agent_started(&connection, "jury").unwrap();
        mark_completed(&connection, "jury").unwrap();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, agent_type, timestamp, sort_order,
                  received_at, agent_dispatch_job_id)
                 VALUES ('jury-reply', 'd1', 'Agent', 'le jury est en place', 'Custom',
                         ?1, 2, ?1, 'jury')",
                [&now],
            )
            .unwrap();
        // The candidate starts after the jury has spoken — and the restart
        // catches it mid-turn.
        claim(&connection, "candidate").unwrap().unwrap();
        mark_agent_started(&connection, "candidate").unwrap();

        let recovery = recover_after_restart(&connection).unwrap();

        assert_eq!(
            recovery.superseded, 0,
            "a sibling answering is not the room speaking past the turn",
        );
        assert_eq!(recovery.requeued, 1);
        assert_eq!(
            get(&connection, "candidate").unwrap().unwrap().status,
            DispatchStatus::Pending,
            "the candidate never got to tell its joke",
        );
    }

    /// The control: a real new user turn still retires what came before it.
    #[test]
    fn a_new_user_turn_still_retires_the_previous_one() {
        let connection = connection();
        enqueue_default(&connection, "old-turn", "mention:u1:Custom");
        claim(&connection, "old-turn").unwrap().unwrap();
        mark_agent_started(&connection, "old-turn").unwrap();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES ('u2', 'd1', 'User', 'en fait non, autre chose', ?1, 2, ?1)",
                [&now],
            )
            .unwrap();

        let recovery = recover_after_restart(&connection).unwrap();

        assert_eq!(recovery.superseded, 1, "the question actually changed");
        assert_eq!(recovery.requeued, 0);
        assert_eq!(
            get(&connection, "old-turn")
                .unwrap()
                .unwrap()
                .last_error
                .as_deref(),
            Some("superseded_by_newer_turns"),
        );
    }

    /// And a reply belonging to an EARLIER turn still retires this one: sharing
    /// a discussion is not sharing a trigger.
    #[test]
    fn a_reply_from_another_turn_still_retires_this_one() {
        let connection = connection();
        let now = Utc::now().to_rfc3339();
        // The stale job belongs to the FIRST turn; `enqueue_for_latest_user`
        // binds to whatever user message is last, so order matters here.
        let stale = enqueue_default(&connection, "stale", "mention:u1:Custom");
        claim(&connection, &stale.id).unwrap().unwrap();
        mark_agent_started(&connection, &stale.id).unwrap();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES ('u-other', 'd1', 'User', 'autre tour', ?1, 5, ?1)",
                [&now],
            )
            .unwrap();
        let other = enqueue_for_latest_user(
            &connection,
            NewLatestUserDispatch {
                id: "other-turn",
                discussion_id: "d1",
                dedupe_key: "mention:u-other:Custom",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        assert_ne!(stale.trigger_message_id, other.trigger_message_id);
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, agent_type, timestamp, sort_order,
                  received_at, agent_dispatch_job_id)
                 VALUES ('other-reply', 'd1', 'Agent', 'réponse', 'Custom', ?1, 6, ?1,
                         'other-turn')",
                [&now],
            )
            .unwrap();

        let recovery = recover_after_restart(&connection).unwrap();

        assert_eq!(
            recovery.superseded, 1,
            "a reply to a different trigger is a genuinely newer turn",
        );
    }

    /// KT-1151 — the judge posts through MCP during its own run, then the
    /// backend restarts. Its own post, stamped or not, is not the room
    /// speaking past the turn; a later human turn still is.
    #[test]
    fn a_restart_never_retires_a_job_for_its_own_agents_post() {
        for stamped in [true, false] {
            let connection = connection();
            connection
                .execute(
                    "UPDATE discussions SET agent = 'OpenCode' WHERE id = 'd1'",
                    [],
                )
                .unwrap();
            enqueue_default(&connection, "judge", "force:u1:OpenCode");
            claim(&connection, "judge").unwrap().unwrap();
            mark_agent_started(&connection, "judge").unwrap();
            let now = Utc::now().to_rfc3339();
            connection
                .execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, content, agent_type, timestamp, sort_order,
                      received_at, agent_dispatch_job_id)
                     VALUES ('judge-post', 'd1', 'Agent', '@codex déposez une blague',
                             'OpenCode', ?1, 2, ?1, ?2)",
                    params![now, stamped.then_some("judge")],
                )
                .unwrap();

            let recovery = recover_after_restart(&connection).unwrap();
            assert_eq!(recovery.superseded, 0, "stamped={stamped}");
            assert_eq!(recovery.requeued, 1, "stamped={stamped}");

            // The control on the same room: a genuinely newer human turn.
            claim(&connection, "judge").unwrap().unwrap();
            connection
                .execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, content, timestamp, sort_order, received_at)
                     VALUES ('u2', 'd1', 'User', 'autre chose', ?1, 3, ?1)",
                    [&now],
                )
                .unwrap();
            assert_eq!(recover_after_restart(&connection).unwrap().superseded, 1);
        }
    }

    /// Another agent's unstamped post is still the room moving on.
    #[test]
    fn another_agents_unstamped_post_still_retires_the_turn() {
        let connection = connection();
        connection
            .execute(
                "UPDATE discussions SET agent = 'OpenCode' WHERE id = 'd1'",
                [],
            )
            .unwrap();
        enqueue_default(&connection, "judge", "force:u1:OpenCode");
        claim(&connection, "judge").unwrap().unwrap();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, agent_type, timestamp, sort_order,
                  received_at)
                 VALUES ('codex-post', 'd1', 'Agent', 'blague', 'Codex', ?1, 2, ?1)",
                [&now],
            )
            .unwrap();
        assert_eq!(recover_after_restart(&connection).unwrap().superseded, 1);
    }

    fn user_turn(connection: &Connection, id: &str, sort_order: i64) {
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES (?1, 'd1', 'User', 'tour', ?2, ?3, ?2)",
                params![id, now, sort_order],
            )
            .unwrap();
    }

    fn enqueue_on(connection: &Connection, id: &str, trigger: &str, sort_order: i64) {
        enqueue(
            connection,
            NewAgentDispatchJob {
                id,
                discussion_id: "d1",
                trigger_message_id: trigger,
                trigger_sort_order: sort_order,
                dedupe_key: &format!("order:{id}"),
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
    }

    /// KT-1151 — the dispatcher spawns a claim per runnable job and whichever
    /// wins used to run. Every claim order must now yield the same, oldest
    /// job: newer peer relaunches never overtake the user turn's own jobs.
    #[test]
    fn jobs_of_one_discussion_run_oldest_first_whatever_the_claim_order() {
        let orders: [[&str; 3]; 6] = [
            ["late", "peer", "user"],
            ["late", "user", "peer"],
            ["peer", "late", "user"],
            ["peer", "user", "late"],
            ["user", "late", "peer"],
            ["user", "peer", "late"],
        ];
        for order in orders {
            let connection = connection();
            user_turn(&connection, "u2", 2);
            user_turn(&connection, "u3", 3);
            // Created newest-trigger first, the way a peer relaunch lands after
            // the root turn's jobs were already queued for a later message.
            enqueue_on(&connection, "late", "u3", 3);
            enqueue_on(&connection, "peer", "u2", 2);
            enqueue_on(&connection, "user", "u1", 1);
            // A second discussion keeps its own head: no cross-room blocking.
            connection
                .execute(
                    "INSERT INTO discussions (id, title, created_at, updated_at)
                     VALUES ('d2', 'Other', datetime('now'), datetime('now'))",
                    [],
                )
                .unwrap();
            connection
                .execute(
                    "INSERT INTO messages
                     (id, discussion_id, role, content, timestamp, sort_order, received_at)
                     VALUES ('o1', 'd2', 'User', 'x', datetime('now'), 9, datetime('now'))",
                    [],
                )
                .unwrap();
            enqueue(
                &connection,
                NewAgentDispatchJob {
                    id: "other",
                    discussion_id: "d2",
                    trigger_message_id: "o1",
                    trigger_sort_order: 9,
                    dedupe_key: "order:other",
                    agent_override: None,
                    chain_prompt_ids: &[],
                    batch_item: None,
                    group_id: None,
                    group_concurrency_limit: None,
                },
            )
            .unwrap();

            let mut served: Vec<String> = Vec::new();
            for _ in 0..3 {
                let mut runnable = list_runnable_ids(&connection, 10).unwrap();
                runnable.sort();
                assert_eq!(runnable.len(), 2, "one head per discussion: {runnable:?}");
                let winners = order
                    .iter()
                    .filter(|id| !served.iter().any(|done| done == *id))
                    .filter_map(|id| claim(&connection, id).unwrap())
                    .map(|job| job.id)
                    .collect::<Vec<_>>();
                assert_eq!(winners.len(), 1, "order {order:?}");
                assert!(runnable.contains(&winners[0]));
                mark_completed(&connection, &winners[0]).unwrap();
                served.push(winners[0].clone());
            }
            assert_eq!(served, ["user", "peer", "late"], "order {order:?}");
            assert!(claim(&connection, "other").unwrap().is_some());
        }
    }

    /// An older job waiting on a backoff holds its place; an exhausted one,
    /// which only the failure scan will ever take, does not block the room.
    #[test]
    fn a_backoff_holds_the_turn_order_and_an_exhausted_job_does_not() {
        let connection = connection();
        user_turn(&connection, "u2", 2);
        enqueue_on(&connection, "older", "u1", 1);
        enqueue_on(&connection, "newer", "u2", 2);
        let later = (Utc::now() + Duration::minutes(5)).to_rfc3339();
        connection
            .execute(
                "UPDATE agent_dispatch_jobs SET available_at = ?1 WHERE id = 'older'",
                [&later],
            )
            .unwrap();
        assert!(list_runnable_ids(&connection, 10).unwrap().is_empty());
        assert!(claim(&connection, "newer").unwrap().is_none());

        connection
            .execute(
                "UPDATE agent_dispatch_jobs SET attempts = ?1 WHERE id = 'older'",
                [i64::from(MAX_DISPATCH_ATTEMPTS)],
            )
            .unwrap();
        assert_eq!(list_runnable_ids(&connection, 10).unwrap(), vec!["newer"]);
        assert!(claim(&connection, "newer").unwrap().is_some());
    }

    #[test]
    fn a_restart_still_replays_a_job_nothing_has_spoken_past() {
        // The control that gives the test above its meaning: if the room did
        // not move, the turn was never answered and is still owed. Retiring it
        // here would trade a wrong answer for a missing one.
        let connection = connection();
        let job = enqueue_default(&connection, "fresh-job", "turn-1");
        claim(&connection, &job.id).unwrap().unwrap();
        mark_agent_started(&connection, &job.id).unwrap();

        let recovery = recover_after_restart(&connection).unwrap();

        assert_eq!(recovery.superseded, 0);
        assert_eq!(recovery.requeued, 1);
        let fresh = get(&connection, "fresh-job").unwrap().unwrap();
        assert_eq!(fresh.status, DispatchStatus::Pending);
        assert_eq!(fresh.last_error.as_deref(), Some("backend_restarted"));
    }

    #[test]
    fn restart_requeues_the_job_and_preserves_its_checkpoint_as_agent_history() {
        let connection = connection();
        let job = enqueue_default(&connection, "checkpoint-job", "turn-1");
        claim(&connection, &job.id).unwrap().unwrap();
        mark_agent_started(&connection, &job.id).unwrap();
        crate::db::discussions::set_partial_response_for_dispatch(
            &connection,
            "d1",
            "analyse sauvegardée avant le reboot",
            (&AgentType::ClaudeCode, Some("sonnet-test")),
            "checkpoint-job",
            &job.trigger_message_id,
            None,
        )
        .unwrap();

        // This is the exact main.rs order: dispatches become retryable before
        // checkpoints are materialised into transcript history.
        let dispatch_recovery = recover_after_restart(&connection).unwrap();
        let recovered_discussions =
            crate::db::discussions::recover_partial_responses(&connection).unwrap();

        assert_eq!(dispatch_recovery.requeued, 1);
        assert_eq!(recovered_discussions, vec!["d1"]);
        let resumed = get(&connection, "checkpoint-job").unwrap().unwrap();
        assert_eq!(resumed.status, DispatchStatus::Pending);
        assert_eq!(resumed.last_error.as_deref(), Some("backend_restarted"));
        let recovered: (String, i64, Option<String>, Option<String>) = connection
            .query_row(
                "SELECT content, recovered_partial, reply_to_message_id,
                        agent_dispatch_job_id
                 FROM messages
                  WHERE discussion_id = 'd1' AND role = 'Agent'
                  ORDER BY sort_order DESC LIMIT 1",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert!(recovered.0.contains("analyse sauvegardée avant le reboot"));
        assert_eq!(recovered.1, 1);
        assert_eq!(recovered.2.as_deref(), Some("u1"));
        assert_eq!(recovered.3.as_deref(), Some("checkpoint-job"));
    }

    #[test]
    fn retiring_a_stale_job_changes_nothing_about_dispatch_idempotence() {
        // DoD-3 asks that the orchestration replay path (KT-318,
        // `orch-dispatch:{exec}:{attempt}`) survive this fix, so both halves of
        // it are pinned here.
        //
        // A dedupe key is spent for good — `enqueue` hands back whatever job
        // already holds it, terminal or not. That predates this change (a
        // Completed or workflow-Cancelled job behaves the same) and is exactly
        // what makes replay idempotent, so retiring a stale job must not be
        // read as freeing its key. A genuine re-dispatch does not need it
        // freed: it carries the next attempt number.
        let connection = connection();
        let job = enqueue_default(&connection, "stale-job", "orch-dispatch:exec-1:1");
        claim(&connection, &job.id).unwrap().unwrap();
        room_moves_past(&connection, 2, "partial-answer");
        assert_eq!(recover_after_restart(&connection).unwrap().superseded, 1);

        // Same key, same job: replaying a dispatch stays a no-op rather than
        // becoming a second run of the same turn.
        let replayed = enqueue_default(&connection, "would-be-duplicate", "orch-dispatch:exec-1:1");
        assert_eq!(
            replayed.id, "stale-job",
            "an idempotent replay must not spawn a second job",
        );
        assert_eq!(replayed.status, DispatchStatus::Cancelled);

        // The next attempt is a different key, and it queues normally: the
        // retirement closes the stale turn without blocking the live one.
        let next_attempt = enqueue_default(&connection, "attempt-2", "orch-dispatch:exec-1:2");
        assert_eq!(next_attempt.id, "attempt-2");
        assert_eq!(next_attempt.status, DispatchStatus::Pending);
    }

    #[test]
    fn explicit_retry_copies_only_the_failed_target_and_is_idempotent() {
        let connection = connection();
        let failed = enqueue(
            &connection,
            NewAgentDispatchJob {
                id: "j-lite-failed",
                discussion_id: "d1",
                trigger_message_id: "u1",
                trigger_sort_order: 1,
                dedupe_key: "turn-1-lite",
                agent_override: Some(&AgentType::LiteLlm),
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        mark_failed(&connection, &failed.id, "vpn unavailable").unwrap();

        let (retry, duplicate) = enqueue_retry(
            &connection,
            "d1",
            "j-lite-failed",
            "click-1",
            "j-lite-retry",
        )
        .unwrap();
        assert!(!duplicate);
        assert_eq!(retry.trigger_message_id, "u1");
        assert_eq!(retry.agent_override, Some(AgentType::LiteLlm));

        let (same, duplicate) = enqueue_retry(
            &connection,
            "d1",
            "j-lite-failed",
            "click-1",
            "must-not-be-inserted",
        )
        .unwrap();
        assert!(duplicate);
        assert_eq!(same.id, "j-lite-retry");
        let count: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs WHERE trigger_message_id = 'u1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 2, "failed LiteLLM + its one retry only");
    }

    #[test]
    fn retry_marks_the_linked_agent_error_without_touching_its_diagnostics() {
        let connection = connection();
        let now = Utc::now().to_rfc3339();
        let content = concat!(
            "[kronn:agent-error]\n",
            r#"{"kind":"agent_error","summary":"LiteLLM indisponible","detail":"VPN requis","retry_dispatch_id":"j-lite-failed","retried":false}"#
        );
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at,
                  agent_dispatch_job_id)
                 VALUES ('m-lite-error', 'd1', 'System', ?1, ?2, 2, ?2, 'j-lite-failed')",
                params![content, now],
            )
            .unwrap();

        mark_error_retried(&connection, "j-lite-failed").unwrap();

        let updated: String = connection
            .query_row(
                "SELECT content FROM messages WHERE id = 'm-lite-error'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let payload: serde_json::Value = serde_json::from_str(
            updated
                .strip_prefix("[kronn:agent-error]\n")
                .expect("structured agent error marker"),
        )
        .unwrap();
        assert_eq!(payload["retried"], true);
        assert_eq!(payload["detail"], "VPN requis");
        assert_eq!(payload["retry_dispatch_id"], "j-lite-failed");
    }

    #[test]
    fn retry_freezes_the_failed_primary_agent_from_the_error_message() {
        let connection = connection();
        let failed = enqueue_default(&connection, "j-primary-failed", "turn-primary");
        mark_failed(&connection, &failed.id, "vpn unavailable").unwrap();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, agent_type, timestamp, sort_order,
                  received_at, agent_dispatch_job_id)
                 VALUES ('m-primary-error', 'd1', 'System', '[kronn:agent-error]',
                         'LiteLlm', ?1, 2, ?1, 'j-primary-failed')",
                [&now],
            )
            .unwrap();
        connection
            .execute("UPDATE discussions SET agent = 'Codex' WHERE id = 'd1'", [])
            .unwrap();

        let (retry, duplicate) = enqueue_retry(
            &connection,
            "d1",
            "j-primary-failed",
            "click-primary",
            "j-primary-retry",
        )
        .unwrap();

        assert!(!duplicate);
        assert_eq!(retry.agent_override, Some(AgentType::LiteLlm));
    }

    #[test]
    fn enqueue_is_idempotent_and_claim_is_exclusive() {
        let connection = connection();
        let first = enqueue_default(&connection, "j1", "message:u1");
        let duplicate = enqueue_default(&connection, "j2", "message:u1");
        assert_eq!(first.id, "j1");
        assert_eq!(duplicate.id, "j1");

        let claimed = claim(&connection, "j1").unwrap().unwrap();
        assert_eq!(claimed.status, DispatchStatus::Running);
        assert_eq!(claimed.attempts, 1);
        assert!(claim(&connection, "j1").unwrap().is_none());
    }

    /// A second discussion, so a per-agent cap can be tested for what it is:
    /// a limit across the whole instance, not the existing one-run-per-room rule.
    fn seed_second_discussion(connection: &Connection) {
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('d2', 'Dispatch 2', ?1, ?1)",
                [&now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES ('u2', 'd2', 'User', 'go', ?1, 1, ?1)",
                [&now],
            )
            .unwrap();
    }

    fn enqueue_for(connection: &Connection, id: &str, discussion: &str, agent: &AgentType) {
        enqueue(
            connection,
            NewAgentDispatchJob {
                id,
                discussion_id: discussion,
                trigger_message_id: if discussion == "d1" { "u1" } else { "u2" },
                trigger_sort_order: 1,
                dedupe_key: id,
                agent_override: Some(agent),
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
    }

    #[test]
    fn claim_refuses_a_second_run_of_an_agent_already_at_its_limit() {
        let connection = connection();
        seed_second_discussion(&connection);
        enqueue_for(&connection, "j-a", "d1", &AgentType::Ollama);
        enqueue_for(&connection, "j-b", "d2", &AgentType::Ollama);

        let limits = r#"{"Ollama":1}"#;
        assert!(claim_with_limits(&connection, "j-a", Some(limits))
            .unwrap()
            .is_some());
        assert!(
            claim_with_limits(&connection, "j-b", Some(limits))
                .unwrap()
                .is_none(),
            "the local model serves one slot: a second run must wait, not queue on it"
        );
    }

    #[test]
    fn claim_leaves_an_agent_absent_from_the_map_uncapped() {
        let connection = connection();
        seed_second_discussion(&connection);
        enqueue_for(&connection, "j-a", "d1", &AgentType::LiteLlm);
        enqueue_for(&connection, "j-b", "d2", &AgentType::LiteLlm);

        // Remote providers are deliberately left out of the map.
        let limits = r#"{"Ollama":1}"#;
        assert!(claim_with_limits(&connection, "j-a", Some(limits))
            .unwrap()
            .is_some());
        assert!(
            claim_with_limits(&connection, "j-b", Some(limits))
                .unwrap()
                .is_some(),
            "a remote endpoint someone else scales must not be held back"
        );
    }

    #[test]
    fn claim_counts_every_agent_on_its_own() {
        let connection = connection();
        seed_second_discussion(&connection);
        enqueue_for(&connection, "j-a", "d1", &AgentType::Ollama);
        enqueue_for(&connection, "j-b", "d2", &AgentType::ClaudeCode);

        let limits = r#"{"Ollama":1,"ClaudeCode":1}"#;
        assert!(claim_with_limits(&connection, "j-a", Some(limits))
            .unwrap()
            .is_some());
        assert!(
            claim_with_limits(&connection, "j-b", Some(limits))
                .unwrap()
                .is_some(),
            "one agent at its cap must not block a different one"
        );
    }

    #[test]
    fn claim_caps_the_sum_of_different_local_agent_families() {
        let connection = connection();
        seed_second_discussion(&connection);
        enqueue_for(&connection, "j-a", "d1", &AgentType::Ollama);
        enqueue_for(&connection, "j-b", "d2", &AgentType::ClaudeCode);

        let limits = r#"{"Ollama":5,"ClaudeCode":5,"__local_global":1}"#;
        assert!(claim_with_limits(&connection, "j-a", Some(limits))
            .unwrap()
            .is_some());
        assert!(
            claim_with_limits(&connection, "j-b", Some(limits))
                .unwrap()
                .is_none(),
            "different local families must still share the machine-wide pool"
        );
    }

    #[test]
    fn remote_agents_neither_consume_nor_obey_the_local_global_pool() {
        let limits = r#"{"Ollama":5,"ClaudeCode":5,"__local_global":1}"#;

        let remote_first = connection();
        seed_second_discussion(&remote_first);
        enqueue_for(&remote_first, "j-remote", "d1", &AgentType::LiteLlm);
        enqueue_for(&remote_first, "j-local", "d2", &AgentType::Ollama);
        assert!(claim_with_limits(&remote_first, "j-remote", Some(limits))
            .unwrap()
            .is_some());
        assert!(claim_with_limits(&remote_first, "j-local", Some(limits))
            .unwrap()
            .is_some());

        let local_first = connection();
        seed_second_discussion(&local_first);
        enqueue_for(&local_first, "j-local", "d1", &AgentType::Ollama);
        enqueue_for(&local_first, "j-remote", "d2", &AgentType::Nvidia);
        assert!(claim_with_limits(&local_first, "j-local", Some(limits))
            .unwrap()
            .is_some());
        assert!(
            claim_with_limits(&local_first, "j-remote", Some(limits))
                .unwrap()
                .is_some(),
            "a remote candidate must bypass a full local pool"
        );
    }

    #[test]
    fn active_dispatches_keep_their_turn_and_concrete_agent() {
        let connection = connection();
        enqueue_default(&connection, "j-default", "message:u1");
        enqueue(
            &connection,
            NewAgentDispatchJob {
                id: "j-ollama",
                discussion_id: "d1",
                trigger_message_id: "u1",
                trigger_sort_order: 1,
                dedupe_key: "message:u1:Ollama",
                agent_override: Some(&AgentType::Ollama),
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        claim(&connection, "j-default").unwrap();

        let active = list_active_for_discussion(&connection, "d1", &AgentType::LiteLlm).unwrap();
        assert_eq!(active.len(), 2);
        assert_eq!(active[0].trigger_message_id, "u1");
        assert_eq!(active[0].agent_type, AgentType::LiteLlm);
        assert_eq!(active[0].status, "Running");
        assert_eq!(active[1].agent_type, AgentType::Ollama);
        assert_eq!(active[1].status, "Pending");
    }

    #[test]
    fn pending_jobs_queue_and_only_one_claims_per_discussion() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        let second = enqueue_default(&connection, "j2", "force:j2");
        assert_eq!(second.id, "j2");

        assert!(claim(&connection, "j1").unwrap().is_some());
        assert!(claim(&connection, "j2").unwrap().is_none());
        assert!(mark_completed(&connection, "j1").unwrap());
        assert!(claim(&connection, "j2").unwrap().is_some());
    }

    #[test]
    fn cancelling_one_dispatch_preserves_same_agent_siblings() {
        let connection = connection();
        enqueue_default(&connection, "j-old", "message:u-old");
        enqueue_default(&connection, "j-new", "message:u-new");
        enqueue_default(&connection, "j-latest", "message:u-latest");
        assert!(claim(&connection, "j-old").unwrap().is_some());

        assert!(cancel_for_discussion_by_id(&connection, "d1", "j-old").unwrap());
        assert_eq!(
            get(&connection, "j-old").unwrap().unwrap().status,
            DispatchStatus::Cancelled
        );
        assert_eq!(
            get(&connection, "j-new").unwrap().unwrap().status,
            DispatchStatus::Pending
        );
        assert_eq!(
            get(&connection, "j-latest").unwrap().unwrap().status,
            DispatchStatus::Pending
        );
        assert!(has_active_for_discussion(&connection, "d1").unwrap());

        assert!(
            !cancel_for_discussion_by_id(&connection, "another-disc", "j-new").unwrap(),
            "a dispatch id is not a cross-discussion cancellation capability"
        );
        assert_eq!(
            get(&connection, "j-new").unwrap().unwrap().status,
            DispatchStatus::Pending
        );
    }

    #[test]
    fn claim_retires_a_queued_job_when_native_agent_is_disabled() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        connection
            .execute(
                "UPDATE discussions
                 SET no_agent = 1, awaiting_agent = 1
                 WHERE id = 'd1'",
                [],
            )
            .unwrap();

        assert_eq!(
            list_runnable_ids(&connection, 10).unwrap(),
            vec!["j1".to_string()],
            "disabled pending work stays visible only long enough for claim to retire it"
        );
        assert!(claim(&connection, "j1").unwrap().is_none());
        let job = get(&connection, "j1").unwrap().unwrap();
        assert_eq!(job.status, DispatchStatus::Cancelled);
        assert_eq!(job.last_error.as_deref(), Some("agent_disabled"));
        assert!(list_runnable_ids(&connection, 10).unwrap().is_empty());
        assert_eq!(
            connection
                .query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = 'd1'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            0
        );
    }

    #[test]
    fn lifecycle_timestamps_distinguish_queue_claim_start_and_settlement() {
        let connection = connection();
        let job = enqueue(
            &connection,
            NewAgentDispatchJob {
                id: "lifecycle-job",
                discussion_id: "d1",
                trigger_message_id: "u1",
                trigger_sort_order: 1,
                dedupe_key: "lifecycle-key",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        assert!(job.claimed_at.is_none());
        assert!(job.agent_started_at.is_none());
        assert!(job.completed_at.is_none());

        let claimed = claim(&connection, "lifecycle-job").unwrap().unwrap();
        assert!(claimed.claimed_at.is_some());
        assert!(claimed.agent_started_at.is_none());
        assert!(mark_agent_started(&connection, "lifecycle-job").unwrap());
        let launching = get(&connection, "lifecycle-job").unwrap().unwrap();
        assert_eq!(launching.progress_phase.as_deref(), Some("launching"));
        assert!(mark_progress(&connection, "lifecycle-job", "upstream_wait", None).unwrap());
        let upstream = get(&connection, "lifecycle-job").unwrap().unwrap();
        assert_eq!(upstream.progress_phase.as_deref(), Some("upstream_wait"));
        assert!(mark_completed(&connection, "lifecycle-job").unwrap());

        let settled = get(&connection, "lifecycle-job").unwrap().unwrap();
        assert!(settled.created_at <= settled.claimed_at.unwrap());
        assert!(settled.agent_started_at.is_some());
        assert!(settled.completed_at >= settled.agent_started_at);
        assert_eq!(settled.status, DispatchStatus::Completed);
    }

    #[test]
    fn disabled_exhausted_job_is_retired_instead_of_reported_failed() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        connection
            .execute(
                "UPDATE agent_dispatch_jobs SET attempts = ?1 WHERE id = 'j1'",
                [i64::from(MAX_DISPATCH_ATTEMPTS)],
            )
            .unwrap();
        connection
            .execute("UPDATE discussions SET no_agent = 1 WHERE id = 'd1'", [])
            .unwrap();

        assert!(list_exhausted_ids(&connection, 10).unwrap().is_empty());
        assert_eq!(
            list_runnable_ids(&connection, 10).unwrap(),
            vec!["j1".to_string()]
        );
        assert!(claim(&connection, "j1").unwrap().is_none());
        assert_eq!(
            get(&connection, "j1").unwrap().unwrap().status,
            DispatchStatus::Cancelled
        );
    }

    #[test]
    fn disabling_native_agent_cancels_every_pending_job_and_clears_awaiting() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        enqueue_default(&connection, "j2", "force:j2");
        crate::db::discussions::set_awaiting_agent(&connection, "d1", true).unwrap();

        assert!(crate::db::discussions::set_disc_no_agent(&connection, "d1", true).unwrap());
        for id in ["j1", "j2"] {
            let job = get(&connection, id).unwrap().unwrap();
            assert_eq!(job.status, DispatchStatus::Cancelled);
            assert_eq!(job.last_error.as_deref(), Some("agent_disabled"));
        }
        assert_eq!(
            connection
                .query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = 'd1'",
                    [],
                    |row| row.get::<_, i64>(0),
                )
                .unwrap(),
            0
        );
    }

    #[test]
    fn disabling_native_agent_rolls_back_the_flag_when_queue_retirement_fails() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        crate::db::discussions::set_awaiting_agent(&connection, "d1", true).unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER reject_agent_disabled_cancellation
                 BEFORE UPDATE OF status ON agent_dispatch_jobs
                 WHEN NEW.status = 'Cancelled'
                 BEGIN
                     SELECT RAISE(ABORT, 'injected cancellation failure');
                 END;",
            )
            .unwrap();

        assert!(
            crate::db::discussions::set_disc_no_agent(&connection, "d1", true).is_err(),
            "the setter must surface a queue-retirement failure"
        );
        assert_eq!(
            connection
                .query_row(
                    "SELECT no_agent, awaiting_agent FROM discussions WHERE id = 'd1'",
                    [],
                    |row| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?)),
                )
                .unwrap(),
            (0, 1),
            "the mode and awaiting flag must roll back together"
        );
        assert_eq!(
            get(&connection, "j1").unwrap().unwrap().status,
            DispatchStatus::Pending
        );
    }

    #[test]
    fn restart_requeues_running_job_without_losing_attempt_count() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        claim(&connection, "j1").unwrap().unwrap();

        assert_eq!(reset_running_after_restart(&connection).unwrap(), 1);
        let recovered = get(&connection, "j1").unwrap().unwrap();
        assert_eq!(recovered.status, DispatchStatus::Pending);
        assert_eq!(recovered.attempts, 1);
        assert_eq!(recovered.last_error.as_deref(), Some("backend_restarted"));
        assert!(claim(&connection, "j1").unwrap().is_some());
    }

    #[test]
    fn restart_never_redispatches_children_of_an_interrupted_workflow() {
        let connection = connection();
        connection
            .execute_batch(
                "INSERT INTO workflows (
                     id, name, trigger_json, steps_json, actions_json,
                     safety_json, enabled, created_at, updated_at
                 ) VALUES (
                     'wf-parent', 'Parent', '\"Manual\"', '[]', '[]', '{}', 1, 'now', 'now'
                 );
                 INSERT INTO workflows (
                     id, name, trigger_json, steps_json, actions_json,
                     safety_json, enabled, created_at, updated_at
                 ) VALUES (
                     'wf-batch', 'Batch', '\"Manual\"', '[]', '[]', '{}', 1, 'now', 'now'
                 );
                 INSERT INTO workflow_runs (
                     id, workflow_id, status, step_results_json, tokens_used,
                     started_at, finished_at, run_type, batch_total,
                     batch_completed, batch_failed
                 ) VALUES (
                     'parent-run', 'wf-parent', 'Interrupted', '[]', 0,
                     'now', 'now', 'linear', 0, 0, 0
                 );
                 INSERT INTO workflow_runs (
                     id, workflow_id, status, step_results_json, tokens_used,
                     started_at, finished_at, run_type, batch_total,
                     batch_completed, batch_failed, parent_run_id
                 ) VALUES (
                     'batch-run', 'wf-batch', 'Interrupted', '[]', 0,
                     'now', 'now', 'batch', 2, 0, 0, 'parent-run'
                 );
                 UPDATE discussions
                    SET workflow_run_id = 'batch-run', awaiting_agent = 1
                  WHERE id = 'd1';",
            )
            .unwrap();
        enqueue(
            &connection,
            NewAgentDispatchJob {
                id: "running-child",
                discussion_id: "d1",
                trigger_message_id: "u1",
                trigger_sort_order: 1,
                dedupe_key: "batch-child-running",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: Some("batch-run"),
                group_concurrency_limit: Some(2),
            },
        )
        .unwrap();
        claim(&connection, "running-child").unwrap().unwrap();
        enqueue(
            &connection,
            NewAgentDispatchJob {
                id: "queued-child",
                discussion_id: "d1",
                trigger_message_id: "u1",
                trigger_sort_order: 1,
                dedupe_key: "batch-child-queued",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: Some("batch-run"),
                group_concurrency_limit: Some(2),
            },
        )
        .unwrap();

        let recovery = recover_after_restart(&connection).unwrap();

        assert_eq!(recovery.requeued, 0);
        assert_eq!(recovery.cancelled_workflow_children, 2);
        let child = get(&connection, "running-child").unwrap().unwrap();
        assert_eq!(child.status, DispatchStatus::Cancelled);
        assert_eq!(
            child.last_error.as_deref(),
            Some("parent_workflow_interrupted")
        );
        assert_eq!(child.attempts, 1, "the spent attempt remains observable");
        let queued = get(&connection, "queued-child").unwrap().unwrap();
        assert_eq!(queued.status, DispatchStatus::Cancelled);
        assert_eq!(queued.attempts, 0, "queued work never spent an attempt");
        let metrics: String = connection
            .query_row(
                "SELECT state FROM workflow_runs WHERE id = 'batch-run'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let metrics: serde_json::Value = serde_json::from_str(&metrics).unwrap();
        assert_eq!(metrics["dispatch_attempts"], 1);
        assert_eq!(metrics["redispatches"], 0);
        assert_eq!(metrics["restart_cancelled_children"], 2);
        assert!(list_runnable_ids(&connection, 10).unwrap().is_empty());
        assert_eq!(
            connection
                .query_row(
                    "SELECT awaiting_agent FROM discussions WHERE id = 'd1'",
                    [],
                    |row| row.get::<_, i64>(0)
                )
                .unwrap(),
            0
        );
    }

    #[test]
    fn dropped_handoff_releases_claim_without_spending_an_attempt() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        claim(&connection, "j1").unwrap().unwrap();

        assert!(release_unstarted_claim(&connection, "j1", "handoff").unwrap());
        let released = get(&connection, "j1").unwrap().unwrap();
        assert_eq!(released.status, DispatchStatus::Pending);
        assert_eq!(released.attempts, 0);
        assert_eq!(released.turn_attempts, 0);
        let reclaimed = claim(&connection, "j1").unwrap().unwrap();
        assert_eq!(reclaimed.attempts, 1);
        assert_eq!(reclaimed.turn_attempts, 1);
    }

    #[test]
    fn unavailable_runtime_defers_without_spending_an_attempt() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        claim(&connection, "j1").unwrap().unwrap();

        assert!(defer_runtime_unavailable(&connection, "j1", 30, "runtime_unavailable").unwrap());
        let deferred = get(&connection, "j1").unwrap().unwrap();
        assert_eq!(deferred.status, DispatchStatus::Pending);
        assert_eq!(deferred.attempts, 0);
        assert_eq!(deferred.turn_attempts, 0);
        assert!(deferred.claimed_at.is_none());
        assert_eq!(deferred.last_error.as_deref(), Some("runtime_unavailable"));
        assert!(
            deferred.available_at > Utc::now(),
            "the dispatcher must not hot-loop while the runtime is absent"
        );
        assert!(
            claim(&connection, "j1").unwrap().is_none(),
            "the job must remain delayed until available_at"
        );
    }

    /// KT-1758 — the count of consecutive deferrals rides in `last_error`, and
    /// the claim that follows each deferral keeps it (every other `last_error`
    /// is cleared there), so the count is still there at the next failure.
    #[test]
    fn the_deferral_count_survives_the_claim_that_follows_it() {
        assert_eq!(
            runtime_unavailable_marker(1, "spawn failed"),
            "runtime_unavailable: spawn failed"
        );
        assert_eq!(
            runtime_unavailable_marker(4, "spawn failed"),
            "runtime_unavailable[4]: spawn failed"
        );
        for (count, reason) in [(1, "spawn failed"), (7, "Task worker refused: x: y")] {
            let marker = runtime_unavailable_marker(count, reason);
            assert_eq!(parse_runtime_unavailable(&marker), Some((count, reason)));
        }
        assert_eq!(
            parse_runtime_unavailable("runtime_unavailable"),
            Some((1, ""))
        );
        assert_eq!(parse_runtime_unavailable("cancelled"), None);
        assert_eq!(parse_runtime_unavailable("runtime_unavailable[x]: y"), None);

        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        claim(&connection, "j1").unwrap().unwrap();
        assert!(defer_runtime_unavailable(
            &connection,
            "j1",
            0,
            &runtime_unavailable_marker(3, "spawn failed")
        )
        .unwrap());
        let reclaimed = claim(&connection, "j1").unwrap().unwrap();
        assert_eq!(
            reclaimed.last_error.as_deref(),
            Some("runtime_unavailable[3]: spawn failed"),
            "the claim keeps the deferral marker"
        );

        // Any other error is still cleared at the claim, as it always was.
        assert!(retry_after(&connection, "j1", 0, "provider_outage_retry").unwrap());
        assert_eq!(claim(&connection, "j1").unwrap().unwrap().last_error, None);
    }

    #[test]
    fn group_limit_prevents_claim_until_a_sibling_finishes() {
        let connection = connection();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('d2', 'Dispatch 2', ?1, ?1)",
                [&now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES ('u2', 'd2', 'User', 'go', ?1, 1, ?1)",
                [&now],
            )
            .unwrap();
        let empty = Vec::new();
        enqueue(
            &connection,
            NewAgentDispatchJob {
                id: "j1",
                discussion_id: "d1",
                trigger_message_id: "u1",
                trigger_sort_order: 1,
                dedupe_key: "message:u1",
                agent_override: None,
                chain_prompt_ids: &empty,
                batch_item: None,
                group_id: Some("batch"),
                group_concurrency_limit: Some(1),
            },
        )
        .unwrap();
        enqueue(
            &connection,
            NewAgentDispatchJob {
                id: "j2",
                discussion_id: "d2",
                trigger_message_id: "u2",
                trigger_sort_order: 1,
                dedupe_key: "message:u2",
                agent_override: None,
                chain_prompt_ids: &empty,
                batch_item: None,
                group_id: Some("batch"),
                group_concurrency_limit: Some(1),
            },
        )
        .unwrap();

        assert!(claim(&connection, "j1").unwrap().is_some());
        assert!(claim(&connection, "j2").unwrap().is_none());
        assert!(mark_completed(&connection, "j1").unwrap());
        assert!(claim(&connection, "j2").unwrap().is_some());
    }

    #[test]
    fn completion_lookup_ignores_recovered_and_unclassified_agent_messages() {
        let connection = connection();
        let job = enqueue_default(&connection, "j1", "message:u1");
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at,
                  recovered_partial)
                 VALUES ('a-recovered', 'd1', 'Agent', 'partial', ?1, 2, ?1, 1)",
                [&now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES ('a-legacy', 'd1', 'Agent', 'unknown', ?1, 3, ?1)",
                [&now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at,
                  agent_run_succeeded, agent_dispatch_job_id)
                 VALUES ('a-other-job', 'd1', 'Agent', 'previous turn', ?1, 4, ?1, 1, 'j0')",
                [&now],
            )
            .unwrap();
        assert!(latest_completed_agent_message(&connection, &job)
            .unwrap()
            .is_none());

        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at,
                  agent_run_succeeded, agent_dispatch_job_id)
                 VALUES ('a-durable', 'd1', 'Agent', 'failed reply', ?1, 5, ?1, 0, 'j1')",
                [&now],
            )
            .unwrap();
        let completion = latest_completed_agent_message(&connection, &job)
            .unwrap()
            .unwrap();
        assert_eq!(completion.0, "a-durable");
        assert_eq!(completion.1, "failed reply");
        assert!(!completion.2);
    }

    #[test]
    fn exhausted_jobs_leave_the_runnable_queue() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        connection
            .execute(
                "UPDATE agent_dispatch_jobs SET attempts = ?1 WHERE id = 'j1'",
                [i64::from(MAX_DISPATCH_ATTEMPTS)],
            )
            .unwrap();

        assert!(list_runnable_ids(&connection, 10).unwrap().is_empty());
        assert_eq!(
            list_exhausted_ids(&connection, 10).unwrap(),
            vec!["j1".to_string()]
        );
    }

    #[test]
    fn watchdog_redispatches_once_then_escalates_durably() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        claim(&connection, "j1").unwrap();
        mark_agent_started(&connection, "j1").unwrap();
        connection
            .execute(
                "UPDATE agent_dispatch_jobs SET agent_started_at = ?1 WHERE id = 'j1'",
                [(Utc::now() - Duration::minutes(5)).to_rfc3339()],
            )
            .unwrap();
        assert_eq!(
            list_watchdog_candidates(&connection, Utc::now())
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            apply_watchdog_stall(&connection, "j1").unwrap(),
            WatchdogTransition::Redispatched
        );
        let first = get(&connection, "j1").unwrap().unwrap();
        assert_eq!(first.status, DispatchStatus::Pending);
        assert_eq!(first.watchdog_redispatches, 1);

        connection
            .execute(
                "UPDATE agent_dispatch_jobs SET available_at = ?1 WHERE id = 'j1'",
                [Utc::now().to_rfc3339()],
            )
            .unwrap();
        claim(&connection, "j1").unwrap();
        mark_agent_started(&connection, "j1").unwrap();
        assert_eq!(
            apply_watchdog_stall(&connection, "j1").unwrap(),
            WatchdogTransition::Escalated
        );
        let second = get(&connection, "j1").unwrap().unwrap();
        assert_eq!(second.status, DispatchStatus::Failed);
        assert_eq!(second.failure_kind.as_deref(), Some("dispatch_stalled"));
    }

    #[test]
    fn quota_exhaustion_is_terminal_and_never_a_watchdog_candidate() {
        let connection = connection();
        enqueue_default(&connection, "j1", "message:u1");
        claim(&connection, "j1").unwrap();
        mark_agent_started(&connection, "j1").unwrap();
        assert!(mark_failed_with_kind(
            &connection,
            "j1",
            "provider plan exhausted",
            "quota_exhausted",
        )
        .unwrap());
        let job = get(&connection, "j1").unwrap().unwrap();
        assert_eq!(job.failure_kind.as_deref(), Some("quota_exhausted"));
        assert!(list_watchdog_candidates(&connection, Utc::now())
            .unwrap()
            .is_empty());
    }

    // ── KT-1539 — one turn per burst of wake-ups ──────────────────────────

    fn peer_event(id: &str) -> crate::models::DiscussionMessage {
        crate::models::DiscussionMessage {
            id: id.to_string(),
            role: crate::models::MessageRole::Agent,
            channel: crate::models::MessageChannel::Main,
            content: format!("report {id}"),
            agent_type: Some(AgentType::OpenCode),
            timestamp: Utc::now(),
            tokens_used: 0,
            session_tokens_at_message: None,
            recovered_partial: false,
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
            author_cli_ordinal: None,
            session_continuity: None,
            access: None,
            kind: Default::default(),
        }
    }

    /// One live peer append for the room's own agent, exactly as the bridge's
    /// append route issues it (no explicit dedupe key, no override).
    fn peer_wake(connection: &Connection, message_id: &str) -> AgentDispatchJob {
        let job_id = format!("job-{message_id}");
        let (_, jobs) =
            crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
                connection,
                "d1",
                &peer_event(message_id),
                &[],
                &[crate::db::discussions::UserDispatchSpec {
                    job_id: &job_id,
                    agent_override: None,
                    dedupe_key: None,
                    connection_id: None,
                }],
                None,
            )
            .unwrap();
        jobs.into_iter().next().expect("one dispatch spec, one job")
    }

    fn jobs_in_room(connection: &Connection) -> Vec<(String, String)> {
        let mut statement = connection
            .prepare(
                "SELECT id, status FROM agent_dispatch_jobs
                 WHERE discussion_id = 'd1' ORDER BY created_at, rowid",
            )
            .unwrap();
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap();
        rows.map(|row| row.unwrap()).collect()
    }

    fn room_message_ids(connection: &Connection) -> Vec<String> {
        let mut statement = connection
            .prepare("SELECT id FROM messages WHERE discussion_id = 'd1' ORDER BY sort_order")
            .unwrap();
        let rows = statement.query_map([], |row| row.get(0)).unwrap();
        rows.map(|row| row.unwrap()).collect()
    }

    #[test]
    fn three_events_in_a_burst_start_one_run_that_sees_all_three() {
        let connection = connection();
        let first = peer_wake(&connection, "e1");
        let second = peer_wake(&connection, "e2");
        let third = peer_wake(&connection, "e3");

        assert_eq!(first.id, second.id, "the second event folds into the first");
        assert_eq!(first.id, third.id, "so does the third");
        assert_eq!(
            jobs_in_room(&connection),
            vec![("job-e1".to_string(), "Pending".to_string())],
            "a burst queues exactly one run"
        );

        // The run that gets claimed reads the room as it stands, which now
        // holds all three events: nothing was dropped by not queueing more.
        let run = claim(&connection, &first.id)
            .unwrap()
            .expect("the one run claims");
        assert_eq!(run.status, DispatchStatus::Running);
        let seen = room_message_ids(&connection);
        for event in ["e1", "e2", "e3"] {
            assert!(seen.contains(&event.to_string()), "{event} is in the room");
        }
        let last_event_order: i64 = connection
            .query_row(
                "SELECT sort_order FROM messages WHERE id = 'e3'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            last_event_order > run.trigger_sort_order,
            "the third event is newer than the run's trigger yet still reaches it"
        );
        assert_eq!(
            list_runnable_ids(&connection, 10).unwrap(),
            Vec::<String>::new(),
            "no second run is left to start after it"
        );
    }

    #[test]
    fn an_event_during_a_run_queues_exactly_one_follow_up() {
        let connection = connection();
        let running = peer_wake(&connection, "e1");
        claim(&connection, &running.id)
            .unwrap()
            .expect("first run claims");

        // Two events land while the turn is Running: the turn has already read
        // the room, so they need a next turn, but one, not one each.
        let follow_up = peer_wake(&connection, "e2");
        let folded = peer_wake(&connection, "e3");
        assert_ne!(follow_up.id, running.id, "a running turn is never reused");
        assert_eq!(folded.id, follow_up.id, "the second late event folds in");
        assert_eq!(
            jobs_in_room(&connection),
            vec![
                ("job-e1".to_string(), "Running".to_string()),
                ("job-e2".to_string(), "Pending".to_string()),
            ],
        );

        // Never parallel: the follow-up cannot be claimed while the run lives.
        assert!(claim(&connection, &follow_up.id).unwrap().is_none());
        mark_completed(&connection, &running.id).unwrap();
        let next = claim(&connection, &follow_up.id)
            .unwrap()
            .expect("the follow-up runs once the first run ends");
        assert_eq!(next.id, "job-e2");
        assert!(room_message_ids(&connection).contains(&"e3".to_string()));
    }

    #[test]
    fn a_replayed_event_returns_its_own_job_and_other_responders_stay_apart() {
        let connection = connection();
        let first = peer_wake(&connection, "e1");
        // The same message id replayed is the same wake, not a new one.
        let replay = enqueue_coalescing_peer_wake(
            &connection,
            NewAgentDispatchJob {
                id: "job-replay",
                discussion_id: "d1",
                trigger_message_id: "e1",
                trigger_sort_order: 2,
                dedupe_key: "peer:e1",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
            None,
        )
        .unwrap();
        assert_eq!(replay.id, first.id);

        // A different responder is a different obligation: never folded.
        let other = enqueue_coalescing_peer_wake(
            &connection,
            NewAgentDispatchJob {
                id: "job-codex",
                discussion_id: "d1",
                trigger_message_id: "e1",
                trigger_sort_order: 2,
                dedupe_key: "peer:e1:Codex",
                agent_override: Some(&AgentType::Codex),
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
            None,
        )
        .unwrap();
        assert_eq!(other.id, "job-codex");
        assert_eq!(jobs_in_room(&connection).len(), 2);
    }

    #[test]
    fn a_job_with_a_named_key_is_never_absorbed_nor_absorbs() {
        let connection = connection();
        // An execution's worker dispatch carries an orchestration key and is
        // bound to its execution: a peer wake must not fold into it...
        enqueue_default(&connection, "job-worker", "orch-reassign:x:1");
        let wake = peer_wake(&connection, "e1");
        assert_eq!(wake.id, "job-e1");
        // ...and a keyed enqueue is not a peer wake, so it is left untouched.
        let keyed = enqueue_coalescing_peer_wake(
            &connection,
            NewAgentDispatchJob {
                id: "job-keyed",
                discussion_id: "d1",
                trigger_message_id: "u1",
                trigger_sort_order: 1,
                dedupe_key: "orch-recovery-review:x:1",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
            None,
        )
        .unwrap();
        assert_eq!(keyed.id, "job-keyed");
        assert_eq!(jobs_in_room(&connection).len(), 3);
    }

    // ── KT-1632 — the cap on local task workers ──

    const CAP_TWO: &str = r#"{"__task_workers":2}"#;

    /// One task worker: an execution, its sub-discussion run by `agent`, and
    /// the worker's pending dispatch. `kind` is the execution's worker kind.
    fn task_worker(connection: &Connection, name: &str, agent: &str, kind: &str) -> String {
        let now = Utc::now().to_rfc3339();
        let room = format!("room-{name}");
        let job = format!("job-{name}");
        connection
            .execute_batch("PRAGMA foreign_keys=OFF;")
            .unwrap();
        connection
            .execute(
                "INSERT INTO discussions (id, title, agent, created_at, updated_at)
                 VALUES (?1, 'worker room', ?2, ?3, ?3)",
                params![room, agent, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES (?1, ?2, 'User', 'brief', ?3, 1, ?3)",
                params![format!("brief-{name}"), room, now],
            )
            .unwrap();
        connection
            .execute(
                "INSERT INTO task_executions
                 (id, orchestration_run_id, task_id, parent_discussion_id,
                  sub_discussion_id, worker_target_kind, worker_agent_type,
                  created_at, updated_at)
                 VALUES (?1, 'run', ?1, 'd1', ?2, ?3, ?4, ?5, ?5)",
                params![format!("exec-{name}"), room, kind, agent, now],
            )
            .unwrap();
        enqueue(
            connection,
            NewAgentDispatchJob {
                id: &job,
                discussion_id: &room,
                trigger_message_id: &format!("brief-{name}"),
                trigger_sort_order: 1,
                dedupe_key: &format!("orch-dispatch:{name}:1"),
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        // Launch order is (created_at, rowid): jobs enqueued in turn keep it
        // even inside one clock tick, so no pause is needed here.
        connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        job
    }

    fn claim_capped(connection: &Connection, id: &str) -> bool {
        claim_with_limits(connection, id, Some(CAP_TWO))
            .unwrap()
            .is_some()
    }

    fn progress_of(connection: &Connection, id: &str) -> (Option<String>, Option<String>) {
        let job = get(connection, id).unwrap().unwrap();
        (job.progress_phase, job.progress_detail)
    }

    fn user_turn_in(connection: &Connection, room: &str, id: &str, sort_order: i64) {
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES (?1, ?2, 'User', 'rework', ?3, ?4, ?3)",
                params![id, room, now, sort_order],
            )
            .unwrap();
    }

    #[test]
    fn verify_turns_get_the_next_slot_in_fifo_order_without_preemption() {
        let connection = connection();
        let running = task_worker(&connection, "running", "ClaudeCode", "agent");
        assert!(claim_capped(&connection, &running));
        let ordinary = task_worker(&connection, "a", "Codex", "agent");
        let first = task_worker(&connection, "z", "Codex", "agent");
        let second = task_worker(&connection, "y", "ClaudeCode", "agent");
        for (name, id) in [("z", &first), ("y", &second)] {
            connection
                .execute(
                    "UPDATE agent_dispatch_jobs SET dedupe_key=?1 WHERE id=?2",
                    params![format!("orch-verify:exec-{name}:1"), id],
                )
                .unwrap();
        }
        // A one-job scan must not hide a later check behind ordinary work.
        assert_eq!(
            list_runnable_ids(&connection, 1).unwrap().as_slice(),
            std::slice::from_ref(&first)
        );
        for (job, place) in [(&first, 1), (&second, 2), (&ordinary, 3)] {
            assert_eq!(
                task_worker_queue_position(&connection, job).unwrap(),
                Some(place)
            );
        }
        assert!(!claim_capped(&connection, &ordinary));
        assert!(!claim_capped(&connection, &second));
        assert!(claim_capped(&connection, &first));
        assert!(!claim_capped(&connection, &second), "the cap still holds");
        assert_eq!(running_task_workers(&connection).unwrap(), 2);
    }

    #[test]
    fn a_backed_off_verification_does_not_hold_an_available_worker_slot() {
        let connection = connection();
        let normal = task_worker(&connection, "normal", "ClaudeCode", "agent");
        let check = task_worker(&connection, "check", "Codex", "agent");
        connection.execute(
            "UPDATE agent_dispatch_jobs SET dedupe_key='orch-verify:exec-check:1', available_at='2999-01-01' WHERE id=?1",
            [&check],
        ).unwrap();
        assert_eq!(
            task_worker_queue_position(&connection, &check).unwrap(),
            None
        );
        assert!(claim_capped(&connection, &normal));
    }

    /// DoD 1 — beyond the cap a worker stays `Pending`, says why, and starts
    /// as soon as a slot frees.
    #[test]
    fn a_task_worker_beyond_the_cap_queues_with_its_reason_and_starts_when_a_slot_frees() {
        let connection = connection();
        let first = task_worker(&connection, "a", "ClaudeCode", "agent");
        let second = task_worker(&connection, "b", "Codex", "agent");
        let third = task_worker(&connection, "c", "ClaudeCode", "agent");

        assert!(claim_capped(&connection, &first));
        assert!(claim_capped(&connection, &second));
        assert!(!claim_capped(&connection, &third), "two slots are taken");
        let held = get(&connection, &third).unwrap().unwrap();
        assert_eq!(held.status, DispatchStatus::Pending);
        assert_eq!(
            progress_of(&connection, &third),
            (
                Some("queued".to_string()),
                Some("task_worker_limit:2/2".to_string())
            )
        );
        // KT-1714 — its own room says it too, and the running ones have no place.
        let place = |job: &str| {
            let room = get(&connection, job).unwrap().unwrap().discussion_id;
            let active = list_active_for_discussion(&connection, &room, &AgentType::Codex).unwrap();
            let shown = active.iter().find(|dispatch| dispatch.id == job).unwrap();
            shown.queue_position
        };
        assert_eq!((place(&first), place(&third)), (None, Some(1)));
        assert_eq!(
            task_worker_queue_position(&connection, &third).unwrap(),
            Some(1)
        );
        // Retrying a held job is a no-op write: the reason does not churn.
        assert!(!claim_capped(&connection, &third));

        mark_completed(&connection, &first).unwrap();
        assert!(claim_capped(&connection, &third), "a freed slot starts it");
        assert_eq!(
            task_worker_queue_position(&connection, &third).unwrap(),
            None
        );
    }

    /// DoD 2 — launch order: whatever claim wins the race, the oldest launch
    /// takes the freed slot.
    #[test]
    fn a_freed_slot_goes_to_the_oldest_launch_whatever_the_claim_order() {
        for newest_first in [false, true] {
            let connection = connection();
            let running_a = task_worker(&connection, "a", "ClaudeCode", "agent");
            let running_b = task_worker(&connection, "b", "ClaudeCode", "agent");
            let older = task_worker(&connection, "c", "ClaudeCode", "agent");
            let newer = task_worker(&connection, "d", "ClaudeCode", "agent");
            assert!(claim_capped(&connection, &running_a));
            assert!(claim_capped(&connection, &running_b));
            assert_eq!(
                task_worker_queue_position(&connection, &older).unwrap(),
                Some(1)
            );
            assert_eq!(
                task_worker_queue_position(&connection, &newer).unwrap(),
                Some(2)
            );

            mark_completed(&connection, &running_a).unwrap();
            let order = if newest_first {
                [&newer, &older]
            } else {
                [&older, &newer]
            };
            let winners: Vec<&String> = order
                .into_iter()
                .filter(|id| claim_capped(&connection, id))
                .collect();
            assert_eq!(winners, [&older], "newest_first={newest_first}");
        }
    }

    /// One saturated provider must not starve the others: an older job that its
    /// own agent cap holds back does not hold the queue.
    #[test]
    fn an_older_worker_held_by_its_own_agent_cap_does_not_block_a_younger_one() {
        let connection = connection();
        let limits = r#"{"__task_workers":3,"Codex":1}"#;
        let running = task_worker(&connection, "a", "Codex", "agent");
        let older = task_worker(&connection, "b", "Codex", "agent");
        let younger = task_worker(&connection, "c", "ClaudeCode", "agent");
        assert!(claim_with_limits(&connection, &running, Some(limits))
            .unwrap()
            .is_some());
        assert!(claim_with_limits(&connection, &older, Some(limits))
            .unwrap()
            .is_none());
        assert!(claim_with_limits(&connection, &younger, Some(limits))
            .unwrap()
            .is_some());
    }

    /// DoD 2 — remote (HTTP) and Ollama workers and ordinary discussion turns
    /// neither count against the cap nor wait on it.
    #[test]
    fn the_cap_never_holds_remote_workers_nor_ordinary_turns() {
        let connection = connection();
        let a = task_worker(&connection, "a", "ClaudeCode", "agent");
        let b = task_worker(&connection, "b", "ClaudeCode", "agent");
        assert!(claim_capped(&connection, &a));
        assert!(claim_capped(&connection, &b));

        for (name, agent) in [
            ("litellm", "LiteLlm"),
            ("nvidia", "Nvidia"),
            ("custom", "Custom"),
            ("ollama", "Ollama"),
        ] {
            let job = task_worker(&connection, name, agent, "agent");
            assert!(claim_capped(&connection, &job), "{agent} is not capped");
            assert_eq!(
                get(&connection, &job).unwrap().unwrap().progress_phase,
                None,
                "{agent} is never reported queued"
            );
        }
        // The same remote workers are not counted as running local ones.
        assert_eq!(running_task_workers(&connection).unwrap(), 2);

        // An ordinary room turn is not a task worker.
        enqueue_default(&connection, "plain", "plain-key");
        assert!(claim_capped(&connection, "plain"));
        assert_eq!(running_task_workers(&connection).unwrap(), 2);
    }

    /// DoD 1 — a re-dispatch (a rework round queues a new turn in the same
    /// room) obeys the same cap.
    #[test]
    fn a_rework_redispatch_queues_behind_the_cap_too() {
        let connection = connection();
        let a = task_worker(&connection, "a", "ClaudeCode", "agent");
        let b = task_worker(&connection, "b", "ClaudeCode", "agent");
        assert!(claim_capped(&connection, &a));
        assert!(claim_capped(&connection, &b));
        mark_completed(&connection, &a).unwrap();
        // A fresh launch takes the freed slot; then room `a` is reworked.
        let launch = task_worker(&connection, "c", "ClaudeCode", "agent");
        assert!(claim_capped(&connection, &launch));
        user_turn_in(&connection, "room-a", "rework-a", 2);
        enqueue(
            &connection,
            NewAgentDispatchJob {
                id: "job-a-rework",
                discussion_id: "room-a",
                trigger_message_id: "rework-a",
                trigger_sort_order: 2,
                dedupe_key: "orch-dispatch:a:2",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        assert!(!claim_capped(&connection, "job-a-rework"));
        assert_eq!(
            progress_of(&connection, "job-a-rework").1.as_deref(),
            Some("task_worker_limit:2/2")
        );
        mark_completed(&connection, &b).unwrap();
        assert!(claim_capped(&connection, "job-a-rework"));
    }

    /// DoD 2 — the queue is the durable `Pending` rows: a restart keeps their
    /// order, the claimed ones go back in line at their original place, and the
    /// cap still bounds what starts next.
    #[test]
    fn the_queue_survives_a_restart_in_launch_order() {
        let connection = connection();
        let a = task_worker(&connection, "a", "ClaudeCode", "agent");
        let b = task_worker(&connection, "b", "ClaudeCode", "agent");
        let c = task_worker(&connection, "c", "ClaudeCode", "agent");
        let d = task_worker(&connection, "d", "ClaudeCode", "agent");
        assert!(claim_capped(&connection, &a));
        assert!(claim_capped(&connection, &b));
        assert!(!claim_capped(&connection, &d));
        assert!(!claim_capped(&connection, &c));
        let reason = progress_of(&connection, &c);
        assert_eq!(reason.1.as_deref(), Some("task_worker_limit:2/2"));

        recover_after_restart(&connection).unwrap();

        // Nothing runs, everything is waiting, in the order of the launches.
        assert_eq!(running_task_workers(&connection).unwrap(), 0);
        for (job, place) in [(&a, 1), (&b, 2), (&c, 3), (&d, 4)] {
            assert_eq!(
                task_worker_queue_position(&connection, job).unwrap(),
                Some(place)
            );
        }
        assert_eq!(
            progress_of(&connection, &c),
            reason,
            "the reason is durable"
        );

        // The cap is enforced again, and the oldest are the ones that start.
        let mut started: Vec<&String> = Vec::new();
        for _ in 0..2 {
            for id in [&d, &c, &b, &a] {
                if !started.contains(&id) && claim_capped(&connection, id) {
                    started.push(id);
                }
            }
        }
        assert_eq!(started, [&a, &b]);
        assert_eq!(running_task_workers(&connection).unwrap(), 2);
    }

    /// Without the key in the limits the claim is unchanged: the in-transaction
    /// callers and every older test keep their behaviour.
    #[test]
    fn no_cap_in_the_limits_means_no_task_worker_cap() {
        let connection = connection();
        let jobs: Vec<String> = ["a", "b", "c"]
            .iter()
            .map(|name| task_worker(&connection, name, "ClaudeCode", "agent"))
            .collect();
        for job in &jobs {
            assert!(claim(&connection, job).unwrap().is_some());
        }
        assert_eq!(running_task_workers(&connection).unwrap(), 3);
    }

    /// Cancelling a queued worker frees its place for the ones behind it.
    #[test]
    fn cancelling_a_queued_worker_moves_the_queue_up() {
        let connection = connection();
        let a = task_worker(&connection, "a", "ClaudeCode", "agent");
        let b = task_worker(&connection, "b", "ClaudeCode", "agent");
        let c = task_worker(&connection, "c", "ClaudeCode", "agent");
        let d = task_worker(&connection, "d", "ClaudeCode", "agent");
        assert!(claim_capped(&connection, &a));
        assert!(claim_capped(&connection, &b));
        assert_eq!(
            task_worker_queue_position(&connection, &d).unwrap(),
            Some(2)
        );
        assert!(cancel_for_discussion_by_id(&connection, "room-c", &c).unwrap());
        assert_eq!(
            task_worker_queue_position(&connection, &d).unwrap(),
            Some(1)
        );
        assert_eq!(task_worker_queue_position(&connection, &c).unwrap(), None);
    }

    fn set_group(connection: &Connection, job: &str, group: &str, limit: u32) {
        connection
            .execute(
                "UPDATE agent_dispatch_jobs
                 SET group_id = ?2, group_concurrency_limit = ?3 WHERE id = ?1",
                params![job, group, limit],
            )
            .unwrap();
    }

    fn put_in_backoff(connection: &Connection, job: &str) {
        connection
            .execute(
                "UPDATE agent_dispatch_jobs SET available_at = ?2 WHERE id = ?1",
                params![job, (Utc::now() + Duration::hours(1)).to_rfc3339()],
            )
            .unwrap();
    }

    /// An older worker that its own group limit holds back would not start
    /// right now, so it must not keep a free slot from a younger one.
    #[test]
    fn an_older_worker_blocked_by_its_group_limit_does_not_stop_a_younger_one() {
        let connection = connection();
        let running = task_worker(&connection, "g1", "ClaudeCode", "agent");
        let older = task_worker(&connection, "g2", "ClaudeCode", "agent");
        let younger = task_worker(&connection, "y", "ClaudeCode", "agent");
        set_group(&connection, &running, "batch", 1);
        set_group(&connection, &older, "batch", 1);
        assert!(claim_capped(&connection, &running));
        assert!(!claim_capped(&connection, &older), "its group is full");
        assert_eq!(
            progress_of(&connection, &older),
            (None, None),
            "the group, not the task-worker cap, holds it: no cap reason"
        );
        assert!(
            claim_capped(&connection, &younger),
            "a slot is free and nothing older could take it"
        );
    }

    /// Same for an older job that waits behind a running turn of its own room
    /// (a rework queued while the previous round still runs).
    #[test]
    fn an_older_worker_waiting_on_its_own_room_does_not_stop_a_younger_one() {
        let connection = connection();
        let limits = r#"{"__task_workers":3}"#;
        let running = task_worker(&connection, "x", "ClaudeCode", "agent");
        assert!(claim_with_limits(&connection, &running, Some(limits))
            .unwrap()
            .is_some());
        user_turn_in(&connection, "room-x", "rework-x", 2);
        enqueue(
            &connection,
            NewAgentDispatchJob {
                id: "job-x-rework",
                discussion_id: "room-x",
                trigger_message_id: "rework-x",
                trigger_sort_order: 2,
                dedupe_key: "orch-dispatch:x:2",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        let younger = task_worker(&connection, "y", "ClaudeCode", "agent");
        assert!(claim_with_limits(&connection, "job-x-rework", Some(limits))
            .unwrap()
            .is_none());
        assert!(claim_with_limits(&connection, &younger, Some(limits))
            .unwrap()
            .is_some());
    }

    /// The reason says the cap held the worker only when the cap did: a job
    /// refused by its own agent's cap is not told "limit 2/2", and a job a
    /// backoff keeps out neither gets the reason nor inflates the places behind.
    #[test]
    fn the_queued_reason_and_positions_count_only_what_the_cap_holds() {
        let connection = connection();
        let limits = r#"{"__task_workers":2,"Codex":1}"#;
        let codex = task_worker(&connection, "a", "Codex", "agent");
        let claude = task_worker(&connection, "b", "ClaudeCode", "agent");
        let held_by_agent = task_worker(&connection, "c", "Codex", "agent");
        let backoff = task_worker(&connection, "d", "ClaudeCode", "agent");
        let waiting = task_worker(&connection, "e", "ClaudeCode", "agent");
        put_in_backoff(&connection, &backoff);
        for id in [&codex, &claude] {
            assert!(claim_with_limits(&connection, id, Some(limits))
                .unwrap()
                .is_some());
        }

        // The pool is full, but the Codex cap holds `c` too: no cap reason.
        for id in [&held_by_agent, &backoff] {
            assert!(claim_with_limits(&connection, id, Some(limits))
                .unwrap()
                .is_none());
            assert_eq!(progress_of(&connection, id), (None, None));
        }
        // `e` is held by the cap alone.
        assert!(claim_with_limits(&connection, &waiting, Some(limits))
            .unwrap()
            .is_none());
        assert_eq!(
            progress_of(&connection, &waiting).1.as_deref(),
            Some("task_worker_limit:2/2")
        );
        // The backoff job is not in line: only `c` is ahead of `e`.
        assert_eq!(
            task_worker_queue_position(&connection, &waiting).unwrap(),
            Some(2)
        );

        // A reason left by the cap is dropped once something else holds the job.
        put_in_backoff(&connection, &waiting);
        assert!(claim_with_limits(&connection, &waiting, Some(limits))
            .unwrap()
            .is_none());
        assert_eq!(progress_of(&connection, &waiting), (None, None));
    }

    /// A review runs in the principal's room and a cancel is a state change:
    /// neither waits on a full cap, and cancelling a worker frees its slot.
    #[test]
    fn reviews_and_cancels_proceed_while_the_cap_is_full() {
        let connection = connection();
        let a = task_worker(&connection, "a", "ClaudeCode", "agent");
        let b = task_worker(&connection, "b", "ClaudeCode", "agent");
        let queued = task_worker(&connection, "c", "ClaudeCode", "agent");
        assert!(claim_capped(&connection, &a));
        assert!(claim_capped(&connection, &b));
        assert!(!claim_capped(&connection, &queued));

        // The principal's review of a delivery: a turn of the parent room.
        enqueue_default(&connection, "review", "orch-recovery-review:a:1");
        assert!(
            claim_capped(&connection, "review"),
            "a review is not capped"
        );
        assert_eq!(running_task_workers(&connection).unwrap(), 2);

        // Cancelling a running worker goes through at once and frees its slot.
        assert!(cancel_for_discussion_by_id(&connection, "room-a", &a).unwrap());
        assert_eq!(
            get(&connection, &a).unwrap().unwrap().status,
            DispatchStatus::Cancelled
        );
        assert_eq!(running_task_workers(&connection).unwrap(), 1);
        assert!(claim_capped(&connection, &queued));
    }

    /// `task_exec_reassign` cancels the replaced dispatch and queues the new
    /// worker's turn in the same room: the slot frees, and the replacement
    /// obeys the cap behind the workers already waiting.
    #[test]
    fn a_reassignment_frees_the_slot_and_its_replacement_queues_in_order() {
        let connection = connection();
        let a = task_worker(&connection, "a", "ClaudeCode", "agent");
        let b = task_worker(&connection, "b", "ClaudeCode", "agent");
        let queued = task_worker(&connection, "c", "ClaudeCode", "agent");
        assert!(claim_capped(&connection, &a));
        assert!(claim_capped(&connection, &b));
        assert!(!claim_capped(&connection, &queued));

        assert!(cancel_for_discussion_by_id(&connection, "room-b", &b).unwrap());
        user_turn_in(&connection, "room-b", "handoff-b", 2);
        enqueue(
            &connection,
            NewAgentDispatchJob {
                id: "job-b-reassigned",
                discussion_id: "room-b",
                trigger_message_id: "handoff-b",
                trigger_sort_order: 2,
                dedupe_key: "orch-reassign:b:1",
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();

        // The freed slot belongs to the older launch, not to the replacement.
        assert!(!claim_capped(&connection, "job-b-reassigned"));
        assert!(claim_capped(&connection, &queued));
        assert!(!claim_capped(&connection, "job-b-reassigned"));
        assert_eq!(
            progress_of(&connection, "job-b-reassigned").1.as_deref(),
            Some("task_worker_limit:2/2")
        );
        assert_eq!(
            task_worker_queue_position(&connection, "job-b-reassigned").unwrap(),
            Some(1)
        );
    }

    /// The path a real job takes into a backoff: queued by the cap, claimed by
    /// the scanner when a slot frees, then sent back for a delay. The cap's
    /// reason must not outlive the claim, or the job would keep telling "2/2"
    /// while it sits out its backoff (the scanner skips it, so nothing else
    /// would ever rewrite it).
    #[test]
    fn a_queued_worker_put_into_backoff_after_its_claim_drops_the_cap_reason() {
        let connection = connection();
        let a = task_worker(&connection, "a", "ClaudeCode", "agent");
        let b = task_worker(&connection, "b", "ClaudeCode", "agent");
        let c = task_worker(&connection, "c", "ClaudeCode", "agent");
        assert!(claim_capped(&connection, &a));
        assert!(claim_capped(&connection, &b));
        assert!(!claim_capped(&connection, &c));
        assert_eq!(
            progress_of(&connection, &c).1.as_deref(),
            Some("task_worker_limit:2/2")
        );

        // A slot frees; the scanner offers `c`, and the claim wins it.
        assert!(cancel_for_discussion_by_id(&connection, "room-a", &a).unwrap());
        assert!(list_runnable_ids(&connection, 64).unwrap().contains(&c));
        assert!(claim_capped(&connection, &c));
        assert_eq!(progress_of(&connection, &c), (None, None));

        // The run could not start: back to `Pending`, in a backoff.
        assert!(retry_after(&connection, &c, 3600, "spawn failed").unwrap());
        assert_eq!(progress_of(&connection, &c), (None, None));
        assert!(
            !list_runnable_ids(&connection, 64).unwrap().contains(&c),
            "the scanner skips a job in backoff"
        );
        assert_eq!(task_worker_queue_position(&connection, &c).unwrap(), None);
    }

    /// A reason already stored on a job that is out of line (a backoff set
    /// without a claim) is not given a place in the queue, which is what the
    /// execution status keys its wording on.
    #[test]
    fn a_worker_in_backoff_has_no_place_in_the_queue() {
        let connection = connection();
        let a = task_worker(&connection, "a", "ClaudeCode", "agent");
        let b = task_worker(&connection, "b", "ClaudeCode", "agent");
        let c = task_worker(&connection, "c", "ClaudeCode", "agent");
        assert!(claim_capped(&connection, &a));
        assert!(claim_capped(&connection, &b));
        assert!(!claim_capped(&connection, &c));
        assert_eq!(
            task_worker_queue_position(&connection, &c).unwrap(),
            Some(1)
        );
        put_in_backoff(&connection, &c);
        assert_eq!(task_worker_queue_position(&connection, &c).unwrap(), None);
    }

    /// Queued task workers are re-tried every scan, so a long queue of them
    /// must not push a review or an ordinary turn out of the scan window.
    #[test]
    fn a_long_task_worker_queue_does_not_hide_a_review_from_the_scan() {
        let connection = connection();
        let workers: Vec<String> = (0..70)
            .map(|i| task_worker(&connection, &format!("w{i:02}"), "ClaudeCode", "agent"))
            .collect();
        enqueue_default(&connection, "review", "orch-recovery-review:w:1");

        let scanned = list_runnable_ids(&connection, 64).unwrap();
        assert!(
            scanned.contains(&"review".to_string()),
            "the review is scanned behind 70 queued workers"
        );
        assert_eq!(
            scanned.iter().filter(|id| workers.contains(id)).count(),
            64,
            "workers keep a window of their own"
        );
        assert!(claim_capped(&connection, "review"));
    }
}
