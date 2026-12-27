//! One call to ask any agent or model, and to follow the answer (KT-2685).
//!
//! A question is an ordinary discussion whose first message starts the asked
//! agent. Its dispatch key names the discussion that asked: it finds the run
//! again, starts a repeated call once and keeps other discussions out.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::Json;
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::core::bridge_token::BridgeCaller;
use crate::db::agent_dispatch::{AgentDispatchJob, DispatchStatus, ASKED_PREFIX};
use crate::db::orchestration::lead;
use crate::db::trust::TrustOrigin;
use crate::models::{
    AgentRunNextCall, AgentRunOutcome, AgentRunState, AgentRunView, AgentType, ApiErrorCode,
    ApiResponse, Discussion, DiscussionMessage, MessageRole, MessageTarget, ModelCostHint,
    ModelTier, SummaryStrategy,
};
use crate::AppState;

const MAX_PROMPT_BYTES: usize = 60_000;
const MAX_ANSWER_CHARS: usize = 20_000;
const MAX_KEY_BYTES: usize = 120;
const MAX_WAIT_SECS: u64 = 90;
/// Questions one discussion may have under way.
const MAX_ACTIVE: i64 = 5;

pub type Refusal = (ApiErrorCode, String);

fn invalid(message: impl Into<String>) -> Refusal {
    (ApiErrorCode::Validation, message.into())
}

fn internal(error: impl std::fmt::Display) -> Refusal {
    (ApiErrorCode::Internal, format!("DB error: {error}"))
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentRunRequest {
    /// Supplied by a joined bridge only. Identifies the origin for recovery.
    #[serde(default)]
    pub session_credential: Option<crate::db::discussion_sessions::SessionCredential>,
    /// Follow this run, or continue it when `prompt` is given.
    #[serde(default)]
    pub run_id: Option<String>,
    /// A `target` of `model_list`.
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub prompt: Option<String>,
    /// `ask` when absent. `code` launches a worker on `task_reference`.
    #[serde(default)]
    pub mode: AgentRunMode,
    #[serde(default)]
    pub task_reference: Option<String>,
    #[serde(default)]
    pub base_rev: Option<String>,
    #[serde(default)]
    pub validations: Option<serde_json::Value>,
    #[serde(default)]
    pub idempotency_key: Option<String>,
    #[serde(default)]
    pub wait_secs: Option<u64>,
    /// The session of a CLI Kronn did not launch, given by its bridge.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Who launches a task, as `task_exec_launch` reads it.
    #[serde(default)]
    pub source_agent: String,
    #[serde(default)]
    pub source_session_id: String,
    #[serde(default)]
    pub room_agent: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRunMode {
    #[default]
    Ask,
    Code,
}

#[derive(Debug, Clone, Serialize)]
pub struct AgentRunReply {
    #[serde(flatten)]
    pub view: AgentRunView,
    #[serde(flatten)]
    pub asked: Option<Asked>,
}

/// What a question adds to the common view.
#[derive(Debug, Clone, Serialize)]
pub struct Asked {
    pub target: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// What the catalogue says of the model before it runs.
    pub cost: ModelCostHint,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// The end of the answer is only in the discussion `run_id` names.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub answer_cut: bool,
}

/// The agent and the connection a `target` of `model_list` names.
pub async fn resolve_target(
    state: &AppState,
    target: &str,
) -> Result<(AgentType, Option<String>), String> {
    let target = target.trim();
    if let Some(id) = target.strip_prefix("http:") {
        let lookup = id.to_string();
        let connection = state
            .db
            .with_read_conn(move |conn| crate::db::external_api_connections::get(conn, &lookup))
            .await
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("no connection `{id}`: `model_list` gives the targets"))?;
        let agent =
            crate::db::external_api_connections::target_for_connection(&connection).agent_type;
        return Ok((agent, Some(connection.id)));
    }
    super::model_inventory::cli_agents()
        .into_iter()
        .chain([AgentType::Ollama])
        .find(|agent| crate::db::model_catalog::agent_runtime_target_id(agent) == target)
        .map(|agent| (agent, None))
        .ok_or_else(|| {
            format!(
            "`{target}` cannot answer a question: use an `agent:` or `http:` target of `model_list`"
        )
        })
}

/// A discussion nobody wrote in yet.
pub fn new_discussion(
    title: String,
    agent: AgentType,
    connection_id: Option<String>,
    model: Option<String>,
    language: String,
    project_id: Option<String>,
) -> Discussion {
    let now = Utc::now();
    Discussion {
        connection_id,
        awaiting_agent: false,
        agent_running: false,
        id: Uuid::new_v4().to_string(),
        project_id,
        title,
        agent: agent.clone(),
        language,
        participants: vec![agent],
        messages: vec![],
        message_count: 0,
        non_system_message_count: 0,
        skill_ids: vec![],
        profile_ids: vec![],
        directive_ids: vec![],
        archived: false,
        pinned: false,
        workspace_mode: "Direct".to_string(),
        workspace_path: None,
        worktree_branch: None,
        tier: ModelTier::Reasoning,
        model,
        pin_first_message: false,
        summary_cache: None,
        summary_up_to_msg_idx: None,
        summary_strategy: SummaryStrategy::default(),
        introspection_call_count: 0,
        shared_id: None,
        shared_with: vec![],
        workflow_run_id: None,
        test_mode_restore_branch: None,
        test_mode_stash_ref: None,
        created_at: now,
        updated_at: now,
    }
}

fn target_id(agent: &AgentType, connection_id: Option<&str>) -> String {
    connection_id.map_or_else(
        || crate::db::model_catalog::agent_runtime_target_id(agent),
        crate::db::model_catalog::http_runtime_target_id,
    )
}

/// What the catalogue says, or `None` when it says nothing.
fn listed_cost(
    conn: &Connection,
    target: &str,
    model: Option<&str>,
) -> anyhow::Result<Option<ModelCostHint>> {
    let Some(model) = model else {
        return Ok(None);
    };
    Ok(crate::db::model_catalog::list_for_target(conn, target)?
        .into_iter()
        .find(|entry| entry.model_id == model)
        .and_then(|entry| {
            entry
                .cost_hint
                .filter(|cost| *cost != ModelCostHint::Unknown)
                .or(entry.listed_cost)
        }))
}

/// Everything asked from `parent`.
fn asked_from(parent: &str) -> String {
    format!("{ASKED_PREFIX}{parent}:")
}

fn asked_by(conn: &Connection, run_id: &str, parent: &str) -> anyhow::Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_dispatch_jobs
          WHERE discussion_id = ?1 AND substr(dedupe_key, 1, length(?2)) = ?2)",
        params![run_id, asked_from(parent)],
        |row| row.get(0),
    )?)
}

/// Why `parent` starts no question now.
fn refuse_start(
    conn: &Connection,
    parent: &str,
    reader: Option<&str>,
) -> anyhow::Result<Option<Refusal>> {
    let works = crate::db::orchestration::get_execution_for_sub_discussion(conn, parent)?.is_some()
        || works_on_a_task(conn, reader)?;
    if works || crate::db::agent_dispatch::is_asked_room(conn, parent)? {
        return Ok(Some(invalid(
            "an agent that answers a question or works on a task cannot start another one: say \
             what you need in your answer",
        )));
    }
    let active: i64 = conn.query_row(
        "SELECT COUNT(*) FROM agent_dispatch_jobs
         WHERE status IN ('Pending', 'Running') AND substr(dedupe_key, 1, length(?1)) = ?1",
        [asked_from(parent)],
        |row| row.get(0),
    )?;
    Ok((active >= MAX_ACTIVE).then(|| {
        (
            ApiErrorCode::Conflict,
            format!("{MAX_ACTIVE} questions are already under way here: wait for one to end"),
        )
    }))
}

/// Whether this CLI session is the worker of a task still open.
fn works_on_a_task(conn: &Connection, reader: Option<&str>) -> anyhow::Result<bool> {
    let Some(reader) = reader else {
        return Ok(false);
    };
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_executions AS execution
          JOIN discussion_sessions AS session ON session.id = execution.worker_cli_session_id
          WHERE session.session_id = ?1 AND session.status != 'left'
            AND execution.status NOT IN ('Done', 'Failed', 'Cancelled'))",
        [reader],
        |row| row.get(0),
    )?)
}

fn question(prompt: &str, author: Option<AgentType>, to: &AgentType) -> DiscussionMessage {
    DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
        model: None,
        lint_report: None,
        id: Uuid::new_v4().to_string(),
        role: MessageRole::Agent,
        channel: Default::default(),
        content: prompt.to_string(),
        agent_type: author,
        timestamp: Utc::now(),
        tokens_used: 0,
        auth_mode: None,
        model_tier: None,
        cost_usd: None,
        author_pseudo: None,
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        target_agent: Some(to.clone()),
        reply_to_message_id: None,
    }
}

struct QuestionAuthor {
    agent: Option<AgentType>,
    credential: Option<crate::db::discussion_sessions::SessionCredential>,
}

/// Post `prompt` in `discussion` and start its agent, inside the caller's transaction.
fn post(
    tx: &Connection,
    discussion: &Discussion,
    prompt: &str,
    author: QuestionAuthor,
    parent: &str,
    key: &str,
) -> anyhow::Result<String> {
    let job = Uuid::new_v4().to_string();
    let message = question(prompt, author.agent, &discussion.agent);
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        tx,
        &discussion.id,
        &message,
        &[MessageTarget::discussion_agent(discussion.agent.clone())],
        &[crate::db::discussions::UserDispatchSpec {
            job_id: &job,
            agent_override: None,
            dedupe_key: Some(key),
            connection_id: discussion.connection_id.as_deref(),
        }],
        None,
    )?;
    if let Some(pk) =
        crate::db::discussion_sessions::launch_owner(tx, author.credential.as_ref(), Some(parent))?
    {
        tx.execute(
            "UPDATE agent_dispatch_jobs SET launch_cli_session_id = ?1 WHERE id = ?2",
            rusqlite::params![pk, job],
        )?;
    }
    Ok(message.id)
}

/// A question and the message that asked it.
struct Turn {
    run_id: String,
    message_id: String,
}

/// The turn a repeated call names, or why its key cannot be used again.
fn repeated(
    conn: &Connection,
    key: &str,
    prompt: &str,
    to: Option<(&str, Option<&str>)>,
) -> anyhow::Result<Option<Result<Turn, Refusal>>> {
    let known = conn
        .query_row(
            "SELECT job.discussion_id, message.id, message.content
             FROM agent_dispatch_jobs AS job
             JOIN messages AS message ON message.id = job.trigger_message_id
             WHERE job.dedupe_key = ?1",
            [key],
            |row| {
                let turn = Turn {
                    run_id: row.get(0)?,
                    message_id: row.get(1)?,
                };
                Ok((turn, row.get::<_, String>(2)?))
            },
        )
        .optional()?;
    let Some((turn, asked)) = known else {
        return Ok(None);
    };
    let same_agent = match to {
        None => true,
        Some((target, model)) => crate::db::discussions::get_discussion(conn, &turn.run_id)?
            .is_some_and(|run| {
                target_id(&run.agent, run.connection_id.as_deref()) == target
                    && run.model.as_deref() == model
            }),
    };
    Ok(Some(if asked == prompt && same_agent {
        Ok(turn)
    } else {
        Err((
            ApiErrorCode::Conflict,
            format!(
                "this idempotency_key already asked something else, in run `{}`",
                turn.run_id
            ),
        ))
    }))
}

struct Ask {
    parent: String,
    agent: AgentType,
    connection_id: Option<String>,
    model: Option<String>,
    prompt: String,
    key: String,
    author: QuestionAuthor,
    opener: Option<TrustOrigin>,
    reader: Option<String>,
}

fn open(conn: &Connection, ask: Ask) -> anyhow::Result<Result<Turn, Refusal>> {
    let tx = conn.unchecked_transaction()?;
    let Some(parent) = crate::db::discussions::get_discussion(&tx, &ask.parent)? else {
        return Ok(Err((
            ApiErrorCode::NotFound,
            "discussion not found".to_string(),
        )));
    };
    let target = target_id(&ask.agent, ask.connection_id.as_deref());
    let to = Some((target.as_str(), ask.model.as_deref()));
    if let Some(known) = repeated(&tx, &ask.key, &ask.prompt, to)? {
        return Ok(known);
    }
    if let Some(refusal) = refuse_start(&tx, &parent.id, ask.reader.as_deref())? {
        return Ok(Err(refusal));
    }
    let title: String = ask.prompt.lines().next().unwrap_or_default().trim().into();
    let mut discussion = new_discussion(
        shorten(&title, 80).0,
        ask.agent,
        ask.connection_id,
        ask.model,
        parent.language,
        parent.project_id,
    );
    discussion.tier = ModelTier::Default;
    crate::db::discussions::insert_discussion(&tx, &discussion)?;
    if let Some(opener) = &ask.opener {
        crate::db::trust::record_opener(
            &tx,
            crate::db::trust::Opened::Room(&discussion.id),
            opener,
        )?;
    }
    let message_id = post(
        &tx,
        &discussion,
        &ask.prompt,
        ask.author,
        &ask.parent,
        &ask.key,
    )?;
    tx.commit()?;
    Ok(Ok(Turn {
        run_id: discussion.id,
        message_id,
    }))
}

fn resume(
    conn: &Connection,
    parent: &str,
    run_id: &str,
    prompt: &str,
    key: &str,
    author: QuestionAuthor,
    reader: Option<&str>,
) -> anyhow::Result<Result<Turn, Refusal>> {
    let tx = conn.unchecked_transaction()?;
    if let Some(known) = repeated(&tx, key, prompt, None)? {
        return Ok(known);
    }
    let owned = asked_by(&tx, run_id, parent)?;
    let discussion = crate::db::discussions::get_discussion(&tx, run_id)?.filter(|_| owned);
    let Some(discussion) = discussion else {
        return Ok(Err(unknown_run(run_id)));
    };
    if crate::db::agent_dispatch::has_active_for_discussion(&tx, run_id)? {
        return Ok(Err((
            ApiErrorCode::Conflict,
            "this agent is still answering: call again with `run_id` alone, then continue".into(),
        )));
    }
    if let Some(refusal) = refuse_start(&tx, parent, reader)? {
        return Ok(Err(refusal));
    }
    let message_id = post(&tx, &discussion, prompt, author, parent, key)?;
    tx.commit()?;
    Ok(Ok(Turn {
        run_id: discussion.id,
        message_id,
    }))
}

fn unknown_run(run_id: &str) -> Refusal {
    (
        ApiErrorCode::NotFound,
        format!("no run `{run_id}` was started from this discussion"),
    )
}

fn shorten(text: &str, limit: usize) -> (String, bool) {
    match text.char_indices().nth(limit) {
        Some((end, _)) => (text[..end].to_string(), true),
        None => (text.to_string(), false),
    }
}

fn view_of(job: &AgentDispatchJob, answered: Option<bool>) -> AgentRunView {
    let error = || {
        job.last_error
            .as_deref()
            .map(|error| shorten(&crate::core::redact::redact_stored_text(error), 600).0)
    };
    let (state, outcome, code, reason) = match (job.status, answered) {
        (DispatchStatus::Pending, _) if job.last_error.is_some() => (
            AgentRunState::Queued,
            None,
            "retrying",
            format!(
                "Kronn tries again at {}: {}",
                job.available_at.to_rfc3339(),
                error().unwrap_or_default()
            ),
        ),
        (DispatchStatus::Pending, _) => (
            AgentRunState::Queued,
            None,
            "queued",
            "The agent has not started yet.".to_string(),
        ),
        (DispatchStatus::Running, _) => (
            AgentRunState::Running,
            None,
            "running",
            "The agent is answering.".to_string(),
        ),
        (DispatchStatus::Completed, Some(true)) => (
            AgentRunState::Succeeded,
            Some(AgentRunOutcome::Succeeded),
            "succeeded",
            "The agent answered. Ask more with `run_id` and `prompt`.".to_string(),
        ),
        (DispatchStatus::Cancelled, _) => (
            AgentRunState::Stopped,
            Some(AgentRunOutcome::Cancelled),
            "cancelled",
            "The run was stopped.".to_string(),
        ),
        (DispatchStatus::Completed | DispatchStatus::Failed, _) => (
            AgentRunState::Stopped,
            Some(AgentRunOutcome::Failed),
            "failed",
            error().unwrap_or_else(|| "The agent ended without a usable answer.".to_string()),
        ),
    };
    AgentRunView {
        run_id: job.discussion_id.clone(),
        version: format!("{}:{}", job.id, job.updated_at.to_rfc3339()),
        state,
        outcome,
        reason_code: code.into(),
        reason,
        next_call: outcome.is_none().then(|| AgentRunNextCall {
            tool: "agent_run".into(),
            arguments: json!({"run_id": job.discussion_id, "wait_secs": 60}),
        }),
    }
}

/// Who reads a run. Only the lead of an execution is told what to do next.
#[derive(Debug, Clone)]
pub enum Reader {
    Cli(String),
    Native(AgentType),
    Unknown,
}

/// `None` when `parent` did not start this run.
fn load(
    conn: &Connection,
    parent: &str,
    run_id: &str,
    reader: &Reader,
    turn: Option<&str>,
    runs_here: impl Fn(&str) -> bool,
) -> anyhow::Result<Option<AgentRunReply>> {
    // The room a task was launched from reads its execution under the same id.
    if let Some(execution) = crate::db::orchestration::get_task_execution(conn, run_id)? {
        if execution.parent_discussion_id != parent {
            return Ok(None);
        }
        let detail = crate::api::orchestration::execution_detail(conn, run_id)?;
        let leads = match reader {
            Reader::Cli(id) => {
                match crate::db::discussion_sessions::find_active_session_by_id(conn, id)? {
                    Some((session, room, agent)) => {
                        room == parent
                            && execution.worker_cli_session_id != Some(session)
                            && lead::permits(
                                conn,
                                run_id,
                                Some(session),
                                &crate::db::orchestration::agent_type_from_db(&agent)?,
                            )?
                    }
                    None => detail.lead.is_none(),
                }
            }
            Reader::Native(agent) => lead::permits(conn, run_id, None, agent)?,
            Reader::Unknown => detail.lead.is_none(),
        };
        let view = crate::api::orchestration::run_view::execution_run_view(&detail, leads);
        return Ok(Some(AgentRunReply { view, asked: None }));
    }
    // The turn asked for, else the last one asked from here: never what someone
    // else wrote there. A retry of that turn is another job on the same message.
    let latest: Option<String> = conn
        .query_row(
            "SELECT retry.id FROM agent_dispatch_jobs AS retry
             WHERE retry.discussion_id = ?1 AND retry.trigger_message_id = (
                 SELECT asked.trigger_message_id FROM agent_dispatch_jobs AS asked
                 WHERE asked.discussion_id = ?1
                   AND substr(asked.dedupe_key, 1, length(?2)) = ?2
                   AND (?3 IS NULL OR asked.trigger_message_id = ?3)
                 ORDER BY asked.trigger_sort_order DESC LIMIT 1)
             ORDER BY retry.created_at DESC, retry.rowid DESC LIMIT 1",
            params![run_id, asked_from(parent), turn],
            |row| row.get(0),
        )
        .optional()?;
    let Some(latest) = latest else {
        return Ok(None);
    };
    let (Some(job), Some(discussion)) = (
        crate::db::agent_dispatch::get(conn, &latest)?,
        crate::db::discussions::get_discussion(conn, run_id)?,
    ) else {
        return Ok(None);
    };
    let answer = crate::db::agent_dispatch::latest_completed_agent_message(conn, &job)?;
    let target = target_id(&discussion.agent, discussion.connection_id.as_deref());
    let view = view_of(&job, answer.as_ref().map(|(_, _, succeeded)| *succeeded));
    let mut asked = Asked {
        cost: match listed_cost(conn, &target, discussion.model.as_deref())? {
            Some(cost) => cost,
            None if discussion.agent == AgentType::Ollama
                && discussion.model.as_deref().is_some_and(runs_here) =>
            {
                ModelCostHint::Free
            }
            None => ModelCostHint::Unknown,
        },
        target,
        model: discussion.model,
        cost_usd: None,
        tokens: None,
        answer: None,
        answer_cut: false,
    };
    if let Some((message_id, content, _)) = answer.filter(|_| view.outcome.is_some()) {
        let (served, tokens, cost): (Option<String>, i64, Option<f64>) = conn.query_row(
            "SELECT model, tokens_used, cost_usd FROM messages WHERE id = ?1",
            [message_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let (text, cut) = shorten(&content, MAX_ANSWER_CHARS);
        asked.answer = Some(text);
        asked.answer_cut = cut;
        asked.model = served.or(asked.model);
        asked.tokens = u64::try_from(tokens).ok().filter(|tokens| *tokens > 0);
        asked.cost_usd = cost;
    }
    Ok(Some(AgentRunReply {
        view,
        asked: Some(asked),
    }))
}

pub async fn wait_and_load(
    state: &AppState,
    parent: &str,
    run_id: &str,
    reader: Reader,
    turn: Option<String>,
    wait_secs: Option<u64>,
) -> Result<AgentRunReply, Refusal> {
    let until = tokio::time::Instant::now()
        + Duration::from_secs(wait_secs.unwrap_or(MAX_WAIT_SECS).min(MAX_WAIT_SECS));
    loop {
        let (from, run, app) = (parent.to_string(), run_id.to_string(), state.clone());
        let (by, asked) = (reader.clone(), turn.clone());
        let reply = state
            .db
            .with_read_conn(move |conn| {
                load(conn, &from, &run, &by, asked.as_deref(), |model| {
                    super::model_inventory::ollama_runs_here(&app, model)
                })
            })
            .await
            .map_err(internal)?
            .ok_or_else(|| unknown_run(run_id))?;
        let under_way = matches!(
            reply.view.state,
            AgentRunState::Queued | AgentRunState::Running
        );
        if !under_way || tokio::time::Instant::now() >= until {
            return Ok(reply);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// The `task_exec_launch` arguments of a `code` request.
pub async fn launch_arguments(
    state: &AppState,
    request: &AgentRunRequest,
) -> Result<serde_json::Value, Refusal> {
    let Some(task) = request.task_reference.as_deref().map(str::trim) else {
        return Err(invalid(
            "`mode: code` works on a ready task: give its `task_reference`",
        ));
    };
    if request.prompt.is_some() || request.run_id.is_some() {
        return Err(invalid(
            "`mode: code` takes `target` and `task_reference`: the task is the brief",
        ));
    }
    let target = request
        .target
        .as_deref()
        .ok_or_else(|| invalid("`target` is required: copy it from `model_list`"))?;
    let (agent, connection_id) = resolve_target(state, target).await.map_err(invalid)?;
    super::model_inventory::refresh_target(state, &agent, connection_id.as_deref()).await;
    let model = match request.model.as_deref() {
        Some(model) => Some(
            offered_model(state, &agent, connection_id.as_deref(), model)
                .await
                .map_err(invalid)?,
        ),
        None => None,
    };
    // A worker behind an HTTP provider answers from the server, not from a CLI.
    let mut worker = if crate::agents::runner::is_http_chat_agent(&agent) {
        MessageTarget::discussion_agent(agent)
    } else {
        MessageTarget::agent(agent)
    };
    worker.connection_id = connection_id;
    let mut arguments = json!({
        "task_reference": task,
        "worker": worker,
        "worker_scope_intent": "generic",
    });
    for (name, value) in [
        ("worker_model", model.map(Into::into)),
        ("base_rev", request.base_rev.clone().map(Into::into)),
        ("validations", request.validations.clone()),
        (
            "idempotency_key",
            request.idempotency_key.clone().map(Into::into),
        ),
    ] {
        if let Some(value) = value {
            arguments[name] = value;
        }
    }
    Ok(arguments)
}

/// Launch a worker as `task_exec_launch` does, with its checks and refusals.
async fn launch(
    state: &AppState,
    parent: &str,
    bridge: Option<BridgeCaller>,
    request: &AgentRunRequest,
) -> Result<String, Refusal> {
    let session = request.source_session_id.clone();
    let works = state
        .db
        .with_read_conn(move |conn| works_on_a_task(conn, Some(&session)))
        .await
        .map_err(internal)?;
    if works {
        return Err(invalid(
            "a worker cannot launch another one: ask the lead of your task",
        ));
    }
    let mut arguments = launch_arguments(state, request).await?;
    arguments["parent_discussion_id"] = json!(parent);
    arguments["source_agent"] = json!(request.source_agent);
    arguments["source_session_id"] = json!(request.source_session_id);
    if let Some(room_agent) = &request.room_agent {
        arguments["room_agent"] = room_agent.clone();
    }
    let body = serde_json::from_value(arguments).map_err(|error| invalid(error.to_string()))?;
    let Json(launched) = crate::api::orchestration::task_exec_launch(
        State(state.clone()),
        bridge.map(axum::Extension),
        Json(body),
    )
    .await;
    match launched.data {
        Some(execution) => Ok(execution.id),
        None => Err((
            ApiErrorCode::Validation,
            launched
                .error
                .unwrap_or_else(|| "the launch was refused".into()),
        )),
    }
}

/// Start a question, continue one, or read a run.
pub async fn request(
    state: &AppState,
    parent: &str,
    author: Option<AgentType>,
    opener: Option<TrustOrigin>,
    request: AgentRunRequest,
) -> Result<AgentRunReply, Refusal> {
    let prompt = request
        .prompt
        .as_deref()
        .map(str::trim)
        .filter(|prompt| !prompt.is_empty())
        .map(str::to_string);
    if prompt.as_ref().is_some_and(|p| p.len() > MAX_PROMPT_BYTES) {
        return Err(invalid(format!(
            "`prompt` holds at most {MAX_PROMPT_BYTES} bytes"
        )));
    }
    let key = request.idempotency_key.as_deref().map(str::trim);
    if key.is_some_and(|key| key.is_empty() || key.len() > MAX_KEY_BYTES) {
        return Err(invalid(format!(
            "`idempotency_key` holds 1 to {MAX_KEY_BYTES} bytes"
        )));
    }
    let key = key.map_or_else(|| Uuid::new_v4().to_string(), str::to_string);
    // One set of keys per run, and one for the calls that start a run.
    let key = format!(
        "{}{}:{key}",
        asked_from(parent),
        request.run_id.as_deref().unwrap_or("ask")
    );
    let reader = request.session_id;
    let reading = author.clone();
    let author = QuestionAuthor {
        agent: author,
        credential: request.session_credential,
    };
    let (run_id, turn) = match (request.run_id, prompt) {
        (Some(run_id), None) => (run_id, None),
        (Some(run_id), Some(prompt)) => {
            if request.target.is_some() || request.model.is_some() {
                return Err(invalid(
                    "a run keeps its agent and model: start another one to change them",
                ));
            }
            let (from, by) = (parent.to_string(), reader.clone());
            let turn = state
                .db
                .with_conn(move |conn| {
                    resume(conn, &from, &run_id, &prompt, &key, author, by.as_deref())
                })
                .await
                .map_err(internal)??;
            state.agent_dispatch_notify.notify_one();
            (turn.run_id, Some(turn.message_id))
        }
        (None, None) => {
            return Err(invalid(
                "give `target` and `prompt` to start, or `run_id` to follow",
            ))
        }
        (None, Some(prompt)) => {
            let target = request
                .target
                .ok_or_else(|| invalid("`target` is required: copy it from `model_list`"))?;
            let (agent, connection_id) = resolve_target(state, &target).await.map_err(invalid)?;
            super::model_inventory::refresh_target(state, &agent, connection_id.as_deref()).await;
            let model = match request.model.as_deref() {
                None => None,
                Some(model) => Some(
                    offered_model(state, &agent, connection_id.as_deref(), model)
                        .await
                        .map_err(invalid)?,
                ),
            };
            let ask = Ask {
                parent: parent.to_string(),
                agent,
                connection_id,
                model,
                prompt,
                key,
                author,
                opener,
                reader: reader.clone(),
            };
            let turn = state
                .db
                .with_conn(move |conn| open(conn, ask))
                .await
                .map_err(internal)??;
            state.agent_dispatch_notify.notify_one();
            (turn.run_id, Some(turn.message_id))
        }
    };
    let reader = match (reader, reading) {
        (Some(session), _) => Reader::Cli(session),
        (None, Some(agent)) => Reader::Native(agent),
        (None, None) => Reader::Unknown,
    };
    wait_and_load(state, parent, &run_id, reader, turn, request.wait_secs).await
}

/// The exact model id, when `agent` offers it on this connection.
pub async fn offered_model(
    state: &AppState,
    agent: &AgentType,
    connection_id: Option<&str>,
    model: &str,
) -> Result<String, String> {
    let model = crate::models::setup::normalize_exact_model(model)?;
    let (agent, asked) = (agent.clone(), model.clone());
    let target = connection_id.map(crate::db::model_catalog::http_runtime_target_id);
    let refusal = state
        .db
        .with_read_conn(move |conn| match target {
            Some(target) => {
                crate::db::model_catalog::model_not_offered_by(conn, &agent, &target, &asked)
            }
            None => crate::db::model_catalog::model_not_offered(conn, &agent, &asked),
        })
        .await
        .map_err(|error| format!("DB error: {error}"))?;
    refusal.map_or(Ok(model), Err)
}

/// POST /api/discussions/{id}/agent-runs
pub async fn run(
    State(state): State<AppState>,
    bridge: Option<axum::Extension<BridgeCaller>>,
    Path(discussion_id): Path<String>,
    Json(body): Json<AgentRunRequest>,
) -> Json<ApiResponse<AgentRunReply>> {
    let caller = bridge.map(|axum::Extension(caller)| caller);
    if body.mode == AgentRunMode::Code {
        let started = launch(&state, &discussion_id, caller, &body).await;
        let reply = match started {
            Ok(run_id) => {
                let lead = Reader::Cli(body.source_session_id.clone());
                wait_and_load(&state, &discussion_id, &run_id, lead, None, Some(0)).await
            }
            Err(refusal) => Err(refusal),
        };
        return Json(match reply {
            Ok(reply) => ApiResponse::ok(reply),
            Err((code, message)) => ApiResponse::err_coded(code, message),
        });
    }
    let opener = caller.as_ref().map(BridgeCaller::trust_origin);
    let launched = caller.and_then(|caller| caller.agent);
    let author = match (launched, body.session_id.clone()) {
        (None, Some(session_id)) => {
            super::review_request::joined_agent(&state, &discussion_id, session_id).await
        }
        (launched, _) => launched,
    };
    let author = author.map(|identity| identity.agent_type);
    Json(
        match request(&state, &discussion_id, author, opener, body).await {
            Ok(reply) => ApiResponse::ok(reply),
            Err((code, message)) => ApiResponse::err_coded(code, message),
        },
    )
}

/// The arguments, as a tool declares them.
pub fn request_schema() -> serde_json::Value {
    json!({
        "target": {"type": "string", "description": "`target` of model_list"},
        "model": {"type": "string"},
        "prompt": {"type": "string"},
        "run_id": {"type": "string", "description": "Follow, or continue with `prompt`"},
        "mode": {"type": "string", "enum": ["ask", "code"]},
        "task_reference": {"type": "string", "description": "`code`: the ready task"},
        "base_rev": {"type": "string"},
        "validations": {"type": "array", "items": {"type": "object"}},
        "wait_secs": {"type": "integer"},
        "idempotency_key": {"type": "string"},
    })
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "agent_run_tests.rs"]
mod tests;
