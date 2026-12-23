//! KT-335 — backend-owned command jobs and scheduled agent wakes.
//!
//! A native model can end its turn after registering work here: the durable row
//! owns the process, and completion creates an ordinary agent dispatch rooted in
//! a deterministic message. Commands are snapshotted Quick Exec definitions —
//! literal argv, bounded cwd and timeout, never a shell string.

use std::path::Path;

use anyhow::{Context, Result};
use axum::extract::{Path as AxumPath, State};
use axum::Json;
use chrono::{Duration, Utc};
use uuid::Uuid;

use crate::core::quick_exec::{self, QuickExecSpec, QuickExecStatus, Summariser};
use crate::core::room_lang::RoomLang;
use crate::models::{
    AgentResumeFailureKind, AgentResumeJobKind, AgentResumeJobStatus, AgentResumeJobView,
    AgentType, ApiErrorCode, ApiResponse, DiscussionMessage, MessageRole, MessageTarget,
    ScheduleAgentWakeRequest, StartAgentBackgroundJobRequest,
};
use crate::{AppState, CancelGuard};

const MAX_WAKE_DELAY_SECONDS: u32 = 7 * 24 * 60 * 60;
const MAX_REASON_CHARS: usize = 1_000;
const MAX_DEDUPE_CHARS: usize = 160;
const DEFAULT_WAKE_BUDGET: u32 = 3;

pub struct NativeAgentJobCaller<'a> {
    pub discussion_id: &'a str,
    pub agent_type: &'a AgentType,
    pub source_dispatch_job_id: Option<&'a str>,
    pub workspace_root: Option<&'a Path>,
}

fn validate_common(reason: &str, dedupe_key: &str) -> Result<()> {
    anyhow::ensure!(!reason.trim().is_empty(), "reason is required");
    anyhow::ensure!(
        reason.chars().count() <= MAX_REASON_CHARS,
        "reason exceeds {MAX_REASON_CHARS} characters"
    );
    anyhow::ensure!(!dedupe_key.trim().is_empty(), "dedupe_key is required");
    anyhow::ensure!(
        dedupe_key.chars().count() <= MAX_DEDUPE_CHARS,
        "dedupe_key exceeds {MAX_DEDUPE_CHARS} characters"
    );
    Ok(())
}

async fn validate_task_link(
    state: &AppState,
    caller: &NativeAgentJobCaller<'_>,
    task_execution_id: Option<&str>,
) -> Result<()> {
    let Some(task_execution_id) = task_execution_id else {
        return Ok(());
    };
    let id = task_execution_id.to_string();
    let discussion_id = caller.discussion_id.to_string();
    let agent_type = caller.agent_type.clone();
    let source_dispatch_job_id = caller.source_dispatch_job_id.map(str::to_string);
    let addressed = state
        .db
        .with_conn(move |conn| {
            let Some(execution) = crate::db::orchestration::get_task_execution(conn, &id)? else {
                return Ok(false);
            };
            if execution.parent_discussion_id == discussion_id {
                return Ok(true);
            }
            let provider_matches = execution
                .worker_agent_type
                .as_deref()
                .map(crate::db::orchestration::agent_type_from_db)
                .transpose()?
                .as_ref()
                == Some(&agent_type);
            Ok(execution.worker_cli_session_id.is_none()
                && execution.sub_discussion_id.as_deref() == Some(discussion_id.as_str())
                && provider_matches
                && execution.dispatch_job_id == source_dispatch_job_id)
        })
        .await?;
    anyhow::ensure!(
        addressed,
        "task execution not found or caller is not a party"
    );
    Ok(())
}

async fn chain_position(
    state: &AppState,
    source_dispatch_job_id: Option<&str>,
) -> Result<(u32, u32)> {
    let Some(dispatch_id) = source_dispatch_job_id else {
        return Ok((0, DEFAULT_WAKE_BUDGET));
    };
    let dispatch_id = dispatch_id.to_string();
    let parent = state
        .db
        .with_conn(move |conn| {
            crate::db::agent_jobs::find_by_completion_dispatch(conn, &dispatch_id)
        })
        .await?;
    let Some(parent) = parent else {
        return Ok((0, DEFAULT_WAKE_BUDGET));
    };
    next_chain_position(parent.view.chain_depth, parent.view.wake_budget)
}

fn next_chain_position(parent_depth: u32, wake_budget: u32) -> Result<(u32, u32)> {
    let next = parent_depth.saturating_add(1);
    anyhow::ensure!(
        next <= wake_budget,
        "agent resume chain budget exhausted ({}/{}) — return control to the user",
        parent_depth,
        wake_budget
    );
    Ok((next, wake_budget))
}

fn scoped_dedupe(caller: &NativeAgentJobCaller<'_>, raw: &str) -> Result<String> {
    let agent = serde_json::to_string(caller.agent_type)?;
    Ok(format!(
        "agent-resume:{}:{}:{}",
        caller.discussion_id,
        agent,
        raw.trim()
    ))
}

pub async fn start_background_job(
    state: &AppState,
    caller: NativeAgentJobCaller<'_>,
    request: StartAgentBackgroundJobRequest,
) -> Result<AgentResumeJobView> {
    validate_common(&request.reason, &request.dedupe_key)?;
    validate_task_link(state, &caller, request.task_execution_id.as_deref()).await?;

    let quick_exec_id = request.quick_exec_id.trim().to_string();
    anyhow::ensure!(!quick_exec_id.is_empty(), "quick_exec_id is required");
    let lookup_id = quick_exec_id.clone();
    let quick = state
        .db
        .with_read_conn(move |conn| {
            let quick = crate::db::quick_execs::get_quick_exec(conn, &lookup_id)?;
            if let Some(quick) = &quick {
                crate::core::repository_resources::ensure_quick_exec_execution_approved(
                    conn, quick,
                )
                .map_err(anyhow::Error::msg)?;
            }
            Ok(quick)
        })
        .await?
        .context("Quick Exec not found")?;
    crate::core::quick_exec_rules::validate_variables(&quick.variables, &request.variables)
        .map_err(anyhow::Error::msg)?;
    let declared_names = quick
        .variables
        .iter()
        .map(|variable| variable.name.as_str())
        .collect::<std::collections::HashSet<_>>();
    anyhow::ensure!(
        request
            .variables
            .keys()
            .all(|name| declared_names.contains(name.as_str())),
        "variables contain an undeclared Quick Exec input"
    );

    let discussion_id = caller.discussion_id.to_string();
    let discussion_project = state
        .db
        .with_conn(move |conn| {
            Ok(
                crate::db::discussions::get_discussion(conn, &discussion_id)?
                    .and_then(|discussion| discussion.project_id),
            )
        })
        .await?;
    anyhow::ensure!(
        quick.project_id.is_none() || quick.project_id == discussion_project,
        "Quick Exec belongs to another project"
    );

    let workspace_root = caller
        .workspace_root
        .context("this discussion has no bounded workspace")?;
    let mut context = crate::workflows::template::TemplateContext::new();
    for variable in &quick.variables {
        if let Some(value) = request.variables.get(&variable.name) {
            context.set(variable.name.clone(), value.clone());
        }
    }
    let argv = quick
        .args
        .iter()
        .map(|argument| context.render_strict(argument))
        .collect::<Result<Vec<_>>>()?;
    if let Some(refusal) = quick_exec_job_refusal(&quick, &argv) {
        anyhow::bail!(refusal);
    }
    let spec = QuickExecSpec {
        binary: quick.command.clone(),
        argv: argv.clone(),
        cwd: workspace_root.to_path_buf(),
        timeout_secs: Some(u64::from(quick.timeout_secs)),
        stdin: None,
        summariser: Summariser::for_command(&quick.command, &argv),
    };
    quick_exec::validate(&spec, &[workspace_root.to_path_buf()])
        .map_err(|error| anyhow::anyhow!("Quick Exec refused: {error}"))?;

    let (chain_depth, wake_budget) = chain_position(state, caller.source_dispatch_job_id).await?;
    let id = Uuid::new_v4().to_string();
    let dedupe_key = scoped_dedupe(&caller, &request.dedupe_key)?;
    let discussion_id = caller.discussion_id.to_string();
    let target_agent = caller.agent_type.clone();
    let source_dispatch_job_id = caller.source_dispatch_job_id.map(str::to_string);
    let task_execution_id = request.task_execution_id.clone();
    let reason = request.reason.trim().to_string();
    let stored = state
        .db
        .with_conn(move |conn| {
            crate::db::agent_jobs::create(
                conn,
                crate::db::agent_jobs::NewAgentResumeJob {
                    id: &id,
                    discussion_id: &discussion_id,
                    target_agent: &target_agent,
                    source_dispatch_job_id: source_dispatch_job_id.as_deref(),
                    task_execution_id: task_execution_id.as_deref(),
                    quick_exec_id: Some(&quick_exec_id),
                    kind: AgentResumeJobKind::Command,
                    dedupe_key: &dedupe_key,
                    reason: &reason,
                    command_spec: Some(&spec),
                    scheduled_at: Utc::now(),
                    chain_depth,
                    wake_budget,
                },
            )
        })
        .await?;
    state.agent_dispatch_notify.notify_one();
    Ok(stored.view)
}

pub async fn schedule_wake(
    state: &AppState,
    caller: NativeAgentJobCaller<'_>,
    request: ScheduleAgentWakeRequest,
) -> Result<(AgentResumeJobView, bool)> {
    enqueue_wake(state, caller, request, false).await
}

/// A generation notifies its caller once per job, independently of any
/// explicit timer requested by the same agent.
pub(crate) async fn schedule_media_wake(
    state: &AppState,
    caller: NativeAgentJobCaller<'_>,
    request: ScheduleAgentWakeRequest,
) -> Result<()> {
    enqueue_wake(state, caller, request, true).await.map(|_| ())
}

async fn enqueue_wake(
    state: &AppState,
    caller: NativeAgentJobCaller<'_>,
    request: ScheduleAgentWakeRequest,
    media: bool,
) -> Result<(AgentResumeJobView, bool)> {
    validate_common(&request.reason, &request.dedupe_key)?;
    anyhow::ensure!(
        (1..=MAX_WAKE_DELAY_SECONDS).contains(&request.delay_seconds),
        "delay_seconds must be between 1 and {MAX_WAKE_DELAY_SECONDS}"
    );
    validate_task_link(state, &caller, request.task_execution_id.as_deref()).await?;
    let (chain_depth, wake_budget) = chain_position(state, caller.source_dispatch_job_id).await?;
    let id = Uuid::new_v4().to_string();
    let key = scoped_dedupe(&caller, &request.dedupe_key)?;
    // An agent cannot opt out of timer coalescing by borrowing a media key.
    let dedupe_key = if !media && request.dedupe_key.trim().starts_with("media-wake:") {
        format!("timer:{key}")
    } else {
        key
    };
    let create = if media {
        crate::db::agent_jobs::create
    } else {
        crate::db::agent_jobs::create_turn_wake
    };
    let discussion_id = caller.discussion_id.to_string();
    let target_agent = caller.agent_type.clone();
    let source_dispatch_job_id = caller.source_dispatch_job_id.map(str::to_string);
    let task_execution_id = request.task_execution_id.clone();
    let reason = request.reason.trim().to_string();
    let scheduled_at = Utc::now() + Duration::seconds(i64::from(request.delay_seconds));
    let proposed = id.clone();
    let stored = state
        .db
        .with_conn(move |conn| {
            create(
                conn,
                crate::db::agent_jobs::NewAgentResumeJob {
                    id: &id,
                    discussion_id: &discussion_id,
                    target_agent: &target_agent,
                    source_dispatch_job_id: source_dispatch_job_id.as_deref(),
                    task_execution_id: task_execution_id.as_deref(),
                    quick_exec_id: None,
                    kind: AgentResumeJobKind::Wake,
                    dedupe_key: &dedupe_key,
                    reason: &reason,
                    command_spec: None,
                    scheduled_at,
                    chain_depth,
                    wake_budget,
                },
            )
        })
        .await?;
    let reused = proposed != stored.view.id;
    if !reused {
        state.agent_dispatch_notify.notify_one();
    }
    Ok((stored.view, reused))
}

fn completion_message(
    lang: RoomLang,
    job: &crate::db::agent_jobs::AgentResumeJobRecord,
    result: Option<&quick_exec::QuickExecResult>,
) -> DiscussionMessage {
    let title = lang.pick(
        "Reprise durable Kronn",
        "Durable resume in Kronn",
        "Reanudación persistente de Kronn",
        "Kronn 持久任务恢复",
    );
    let job_label = lang.pick("Tâche", "Job", "Tarea", "任务");
    let reason = lang.pick("Raison", "Reason", "Motivo", "原因");
    let guidance = lang.pick(
        "Relisez l’état enregistré avant d’agir. Ne rejouez pas le travail déjà terminé.",
        "Check the saved state before acting. Do not repeat completed work.",
        "Consulta el estado guardado antes de actuar. No repitas el trabajo ya terminado.",
        "操作前请查看已保存的状态。请勿重复已完成的工作。",
    );
    let result_block = match result {
        None => lang
            .pick(
                "Réveil programmé arrivé à échéance.",
                "Scheduled wake is due.",
                "Ha llegado la hora del aviso programado.",
                "定时唤醒时间已到。",
            )
            .to_string(),
        Some(result) => {
            let status = lang.pick(
                "État de la commande",
                "Command status",
                "Estado del comando",
                "命令状态",
            );
            let exit = lang.pick("code de sortie", "exit code", "código de salida", "退出码");
            let summary = lang.pick("Résumé", "Summary", "Resumen", "摘要");
            let code = result.exit_code.map_or_else(
                || {
                    lang.pick("inconnu", "unknown", "desconocido", "未知")
                        .to_string()
                },
                |code| code.to_string(),
            );
            format!(
                "{status} `{:?}` ({exit} {code}, {} ms).\n\n**{summary}**\n{}",
                result.status, result.duration_ms, result.summary
            )
        }
    };
    DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
        model: None,
        lint_report: None,
        id: format!("agent-resume-result:{}", job.view.id),
        role: MessageRole::User,
        channel: crate::models::MessageChannel::Main,
        content: format!(
            "**{title}**\n\n{job_label} `{}`\n{reason} {}\n{}\n\n{guidance}",
            job.view.id, job.view.reason, result_block
        ),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        auth_mode: None,
        model_tier: None,
        cost_usd: None,
        author_pseudo: Some(
            lang.pick(
                "⏱ Kronn · reprise durable",
                "⏱ Kronn · durable resume",
                "⏱ Kronn · reanudación persistente",
                "⏱ Kronn · 持久任务恢复",
            )
            .into(),
        ),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        target_agent: None,
        reply_to_message_id: None,
    }
}

pub(crate) fn settle_and_dispatch(
    conn: &rusqlite::Connection,
    job: &crate::db::agent_jobs::AgentResumeJobRecord,
    result: Option<&quick_exec::QuickExecResult>,
) -> Result<Option<String>> {
    if !job.view.status.is_active() {
        return Ok(job.view.completion_dispatch_id.clone());
    }
    let transaction = conn.unchecked_transaction()?;
    let current = crate::db::agent_jobs::get(&transaction, &job.view.id)?
        .context("agent resume job vanished before settlement")?;
    if current.view.status != AgentResumeJobStatus::Running {
        return Ok(current.view.completion_dispatch_id);
    }
    // KT-2209 — a child of a stopped batch is not dispatched again: its job
    // (claimed before Stop settled the run) is cancelled, with no dispatch.
    if crate::db::agent_jobs::discussion_batch_stopped(&transaction, &current.view.discussion_id)? {
        crate::db::agent_jobs::cancel(&transaction, &current.view.id, &current.view.discussion_id)?;
        transaction.commit()?;
        return Ok(None);
    }
    let lang = crate::db::discussions::room_lang(&transaction, &current.view.discussion_id);
    let message = completion_message(lang, &current, result);
    let target = MessageTarget::agent(current.view.target_agent.clone());
    let dispatch_id = Uuid::new_v4().to_string();
    let dispatch_dedupe = format!("agent-resume-completion:{}", current.view.id);
    let dispatches = [crate::db::discussions::UserDispatchSpec {
        job_id: &dispatch_id,
        agent_override: Some(&current.view.target_agent),
        dedupe_key: Some(&dispatch_dedupe),
        connection_id: None,
    }];
    let (_, jobs) = crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        &transaction,
        &current.view.discussion_id,
        &message,
        &[target],
        &dispatches,
        None,
    )?;
    let [dispatch] = &jobs[..] else {
        anyhow::bail!(
            "agent resume completion expected one dispatch, got {}",
            jobs.len()
        );
    };
    let terminal_status = match result.map(|value| value.status) {
        None | Some(QuickExecStatus::Passed) => AgentResumeJobStatus::Completed,
        Some(_) => AgentResumeJobStatus::Failed,
    };
    let failure_kind = (terminal_status == AgentResumeJobStatus::Failed)
        .then_some(AgentResumeFailureKind::CommandFailed);
    let last_error = (terminal_status == AgentResumeJobStatus::Failed).then(|| {
        result
            .map(|value| value.summary.as_str())
            .unwrap_or("command failed")
    });
    anyhow::ensure!(
        crate::db::agent_jobs::settle(
            &transaction,
            crate::db::agent_jobs::SettleAgentResumeJob {
                id: &current.view.id,
                terminal_status,
                result,
                failure_kind,
                last_error,
                completion_dispatch_id: &dispatch.id,
            },
        )?,
        "agent resume job changed state during settlement"
    );
    if let Some(execution_id) = current.view.task_execution_id.as_deref() {
        if crate::db::orchestration::get_task_execution(&transaction, execution_id)?
            .is_some_and(|execution| !execution.status.is_terminal())
        {
            crate::db::orchestration::attach_execution_dispatch(
                &transaction,
                execution_id,
                &dispatch.id,
            )?;
        }
    }
    transaction.commit()?;
    Ok(Some(dispatch.id.clone()))
}

/// The KT-1017 checks a Quick Exec run gets anywhere else: the saved line
/// (with its approval and writer), then the rendered argv.
fn quick_exec_job_refusal(quick: &crate::models::QuickExec, argv: &[String]) -> Option<String> {
    // KT-2212 round 13 — a stored command the save rules now refuse (a
    // wrapper or launcher such as `rtk`, a non-ASCII or denied name, saved
    // before the rule) never runs, here as on every other path; no
    // activation unblocks it. Round 14: `saved_quick_exec_waiting` below
    // already reports a stale line as waiting, so this check is defence in
    // depth, kept so the refusal names why (the stale command) first and
    // stays if that rule ever changes.
    if let Some(refusal) = crate::core::quick_exec_rules::stale_quick_exec_refusal(quick) {
        return Some(refusal);
    }
    // KT-2212 — a line an agent saved waits for a human's activation whatever
    // its arguments, exactly as `qe_run` refuses it.
    if let Some((_, message)) = crate::core::inline_code::saved_quick_exec_waiting(quick) {
        return Some(message);
    }
    // A line only a trust level approved runs under the vault sandbox, which
    // the background runner does not apply: it runs in the foreground only.
    if quick.approved_by_trust == Some(true) {
        return Some(format!(
            "Action rapide CLI « {} » : approuvée par un niveau de confiance, elle tourne sous le \
             sandbox du coffre, au premier plan seulement (`qe_run`), pas en tâche de fond. \
             Une activation humaine la rend utilisable en tâche de fond.",
            quick.name
        ));
    }
    let step = crate::models::WorkflowStep {
        name: quick.name.clone(),
        step_type: crate::models::StepType::Exec,
        exec_command: Some(quick.command.clone()),
        exec_args: quick.args.clone(),
        exec_unmodelled_args_approved: quick.unmodelled_args_approved,
        exec_agent_written: quick.agent_written,
        ..Default::default()
    };
    crate::core::inline_code::runtime_refusal(&step).or_else(|| {
        crate::core::inline_code::rendered_refusal(
            &quick.name,
            &quick.command,
            &quick.args,
            argv,
            crate::core::quick_exec_rules::quick_exec_trust(quick),
        )
    })
}

/// KT-2209 — register job `id`'s `agent-job:` token, then claim the job. The
/// token is in the registry before the claim can succeed: « Stop the batch »
/// marks the run stopped, then cancels the children's jobs and signals their
/// tokens, so a job claimed before the run was stopped always has its token
/// signalled, and one claimed after is refused. `None` when the claim is
/// refused (the token is then dropped from the registry).
///
/// The runner can spawn two tasks for one Pending job (it rescans on every
/// notify). The key is reserved with `try_insert`: when it is already held,
/// another task is claiming or running this job, so this one claims nothing
/// and leaves that task's token in place. With a plain `insert`, the second
/// task replaced the first one's token, and its refused claim then removed the
/// key: the winner's command could no longer be stopped or seen as live work.
pub(crate) async fn claim_with_token(
    state: &AppState,
    id: &str,
) -> Option<(crate::db::agent_jobs::AgentResumeJobRecord, CancelGuard)> {
    let guard = CancelGuard::try_insert(&state.cancel_registry, format!("agent-job:{id}"))?;
    let claim_id = id.to_string();
    match state
        .db
        .with_conn(move |conn| crate::db::agent_jobs::claim_unless_batch_stopped(conn, &claim_id))
        .await
    {
        Ok(Some(job)) => Some((job, guard)),
        Ok(None) => None,
        Err(error) => {
            tracing::error!(job_id = %id, "agent resume job claim failed: {error}");
            None
        }
    }
}

pub(crate) async fn run_job(state: AppState, id: String) {
    let Some((job, guard)) = claim_with_token(&state, &id).await else {
        return;
    };
    // A cancel takes the token at once: this entry stays until the job has ended.
    let _running =
        crate::AgentRuntimeGuard::insert(&state.agent_runtime_registry, format!("agent-job:{id}"));

    let result = if job.view.kind == AgentResumeJobKind::Command {
        let Some(spec) = job.command_spec.clone() else {
            release_job(&state, &job.view.id, "command job lost its immutable spec").await;
            return;
        };
        let validated = match quick_exec::validate(&spec, std::slice::from_ref(&spec.cwd)) {
            Ok(validated) => validated,
            Err(error) => {
                release_job(
                    &state,
                    &job.view.id,
                    &format!("snapshotted command refused: {error}"),
                )
                .await;
                return;
            }
        };
        // A token signalled since the claim (Stop, a delete) came with the
        // job's row cancelled: the command is not started at all.
        if guard.token.is_cancelled() {
            return;
        }
        let result = quick_exec::run(&validated, None, &guard.token).await;
        drop(guard);
        match result {
            Ok(result) => Some(result),
            Err(error) => {
                release_job(
                    &state,
                    &job.view.id,
                    &format!("command runtime failed: {error}"),
                )
                .await;
                return;
            }
        }
    } else {
        None
    };

    let settle_job = job.clone();
    let settle_result = result.clone();
    match state
        .db
        .with_conn(move |conn| settle_and_dispatch(conn, &settle_job, settle_result.as_ref()))
        .await
    {
        Ok(Some(_)) => {
            state.agent_dispatch_notify.notify_one();
        }
        Ok(None) => {}
        Err(error) => {
            release_job(
                &state,
                &job.view.id,
                &format!("completion dispatch failed: {error}"),
            )
            .await;
        }
    }
}

async fn release_job(state: &AppState, id: &str, error: &str) {
    // The reason is in hand here and used to go only into the row. A job that
    // cannot validate is retried every 10 seconds — 8 640 times a day — while
    // the room stays silent, `kronn` logs nothing, and no screen lists resume
    // jobs. One line is the difference between a mystery and a grep.
    tracing::warn!(job_id = %id, "agent resume job released: {error}");
    let id = id.to_string();
    let error = error.to_string();
    if let Err(db_error) = state
        .db
        .with_conn(move |conn| crate::db::agent_jobs::release_after_error(conn, &id, &error))
        .await
    {
        tracing::error!("agent resume job release failed: {db_error}");
    }
    state.agent_dispatch_notify.notify_one();
}

pub fn start_agent_resume_runner(state: AppState) {
    tokio::spawn(async move {
        loop {
            let ids = state
                .db
                .with_conn(|conn| crate::db::agent_jobs::list_runnable_ids(conn, 32))
                .await
                .unwrap_or_else(|error| {
                    tracing::error!("agent resume job scan failed: {error}");
                    Vec::new()
                });
            for id in ids {
                tokio::spawn(run_job(state.clone(), id));
            }
            tokio::select! {
                _ = state.agent_dispatch_notify.notified() => {}
                _ = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
            }
        }
    });
}

pub async fn list_for_discussion(
    State(state): State<AppState>,
    AxumPath(discussion_id): AxumPath<String>,
) -> Json<ApiResponse<Vec<AgentResumeJobView>>> {
    let result = state
        .db
        .with_conn(move |conn| crate::db::agent_jobs::list_for_discussion(conn, &discussion_id))
        .await;
    match result {
        Ok(jobs) => Json(ApiResponse::ok(jobs)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            error.to_string(),
        )),
    }
}

pub async fn cancel(
    State(state): State<AppState>,
    AxumPath((discussion_id, job_id)): AxumPath<(String, String)>,
) -> Json<ApiResponse<AgentResumeJobView>> {
    let id = job_id.clone();
    let discussion = discussion_id.clone();
    let cancelled = state
        .db
        .with_conn(move |conn| crate::db::agent_jobs::cancel(conn, &id, &discussion))
        .await;
    match cancelled {
        Ok(true) => {
            if let Ok(mut registry) = state.cancel_registry.lock() {
                if let Some(token) = registry.remove(&format!("agent-job:{job_id}")) {
                    token.cancel();
                }
            }
            let lookup_id = job_id;
            match state
                .db
                .with_conn(move |conn| crate::db::agent_jobs::get(conn, &lookup_id))
                .await
            {
                Ok(Some(job)) => Json(ApiResponse::ok(job.view)),
                Ok(None) => Json(ApiResponse::err_coded(
                    ApiErrorCode::NotFound,
                    "agent resume job not found",
                )),
                Err(error) => Json(ApiResponse::err_coded(
                    ApiErrorCode::Internal,
                    error.to_string(),
                )),
            }
        }
        Ok(false) => Json(ApiResponse::err_coded(
            ApiErrorCode::Conflict,
            "agent resume job is not active or belongs to another discussion",
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            error.to_string(),
        )),
    }
}

/// [`run_job`], for the tests that run a resume job of a stopped batch.
#[cfg(any(test, feature = "test-support"))]
pub async fn run_job_for_tests(state: AppState, id: String) {
    run_job(state, id).await
}

/// [`claim_with_token`], for the tests that race a claim into « Stop the batch ».
#[cfg(any(test, feature = "test-support"))]
pub async fn claim_with_token_for_tests(
    state: &AppState,
    id: &str,
) -> Option<(crate::db::agent_jobs::AgentResumeJobRecord, CancelGuard)> {
    claim_with_token(state, id).await
}

/// [`settle_and_dispatch`], for the tests that settle a job of a stopped batch.
#[cfg(any(test, feature = "test-support"))]
pub fn settle_and_dispatch_for_tests(
    conn: &rusqlite::Connection,
    job: &crate::db::agent_jobs::AgentResumeJobRecord,
) -> Result<Option<String>> {
    settle_and_dispatch(conn, job, None)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use rusqlite::Connection;

    /// A background job runs a saved Quick Exec with agent-chosen values:
    /// the saved line, its approval and the rendered argv are checked.
    #[test]
    fn a_background_quick_exec_gets_the_exec_checks() {
        let quick = |command: &str, args: &[&str], approved: bool| crate::models::QuickExec {
            approved_by_trust: None,
            id: "qe".into(),
            name: "job".into(),
            icon: String::new(),
            description: String::new(),
            project_id: None,
            command: command.into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            timeout_secs: 10,
            output_format: crate::models::CollectQuickExecOutputFormat::Text,
            variables: vec![],
            pinned: false,
            unmodelled_args_approved: approved.then_some(true),
            agent_written: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        let argv = |items: &[&str]| items.iter().map(|arg| arg.to_string()).collect::<Vec<_>>();
        let code = quick("python3", &["-c", "print('{{x}}')"], true);
        assert!(quick_exec_job_refusal(&code, &argv(&["-c", "print('a')"])).is_some());
        let unapproved = quick("git", &["log", "{{x}}"], false);
        assert!(quick_exec_job_refusal(&unapproved, &argv(&["log", "main"])).is_some());
        let approved = quick("git", &["fetch", "{{r}}"], true);
        assert!(quick_exec_job_refusal(&approved, &argv(&["fetch", "origin"])).is_none());
        assert!(
            quick_exec_job_refusal(&approved, &argv(&["fetch", "--upload-pack=touch x"])).is_some()
        );
        let mut agent = quick(
            "python3",
            &["-c", "import sys; print(sys.argv[1])", "{{x}}"],
            false,
        );
        assert!(quick_exec_job_refusal(&agent, &argv(&["-c", "c", "a"])).is_none());
        agent.agent_written = Some(true);
        assert!(quick_exec_job_refusal(&agent, &argv(&["-c", "c", "a"])).is_some());

        // KT-2212: an agent's static line waits for a human too, and a line
        // only a trust level approved never runs outside the vault sandbox.
        let mut static_line = quick("python3", &["-c", "print(1)"], false);
        static_line.agent_written = Some(true);
        let refusal = quick_exec_job_refusal(&static_line, &argv(&["-c", "print(1)"]));
        assert!(
            refusal
                .as_deref()
                .is_some_and(|refusal| refusal.contains("en attente d'activation")),
            "{refusal:?}"
        );
        static_line.unmodelled_args_approved = Some(true);
        assert!(quick_exec_job_refusal(&static_line, &argv(&["-c", "print(1)"])).is_none());
        static_line.approved_by_trust = Some(true);
        assert!(quick_exec_job_refusal(&static_line, &argv(&["-c", "print(1)"])).is_some());

        // KT-2212 round 13: a human's line stored before round 11 with a
        // launcher as its command (`rtk proxy …`) is stale: refused, even
        // activated, with the way out.
        let stale = quick("rtk", &["proxy", "git", "status"], true);
        let refusal = quick_exec_job_refusal(&stale, &argv(&["proxy", "git", "status"]));
        assert!(
            refusal
                .as_deref()
                .is_some_and(|refusal| refusal.contains("is no longer accepted")),
            "{refusal:?}"
        );
    }

    #[test]
    fn common_fields_refuse_empty_and_unbounded_values() {
        assert!(validate_common("", "key").is_err());
        assert!(validate_common("reason", "").is_err());
        assert!(validate_common(&"r".repeat(MAX_REASON_CHARS + 1), "key").is_err());
        assert!(validate_common("reason", &"k".repeat(MAX_DEDUPE_CHARS + 1)).is_err());
    }

    #[test]
    fn wake_chain_budget_allows_n_and_refuses_n_plus_one() {
        assert_eq!(next_chain_position(2, 3).unwrap(), (3, 3));
        let error = next_chain_position(3, 3).unwrap_err().to_string();
        assert!(error.contains("budget exhausted"));
    }

    #[test]
    fn completion_dispatch_is_exactly_once_under_replay() {
        let connection = Connection::open_in_memory().unwrap();
        connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run(&connection).unwrap();
        let now = Utc::now().to_rfc3339();
        connection
            .execute(
                "INSERT INTO discussions (id, title, agent, language, created_at, updated_at)
                 VALUES ('d1', 'Resume', 'Ollama', 'fr', ?1, ?1)",
                [&now],
            )
            .unwrap();
        crate::db::agent_jobs::create(
            &connection,
            crate::db::agent_jobs::NewAgentResumeJob {
                id: "resume-once",
                discussion_id: "d1",
                target_agent: &AgentType::Ollama,
                source_dispatch_job_id: None,
                task_execution_id: None,
                quick_exec_id: None,
                kind: AgentResumeJobKind::Wake,
                dedupe_key: "resume:d1:once",
                reason: "external state ready",
                command_spec: None,
                scheduled_at: Utc::now(),
                chain_depth: 0,
                wake_budget: 3,
            },
        )
        .unwrap();
        let running = crate::db::agent_jobs::claim(&connection, "resume-once")
            .unwrap()
            .unwrap();
        let first = settle_and_dispatch(&connection, &running, None)
            .unwrap()
            .unwrap();
        let replay = settle_and_dispatch(&connection, &running, None)
            .unwrap()
            .unwrap();
        assert_eq!(first, replay);
        let messages: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM messages WHERE id = 'agent-resume-result:resume-once'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let dispatches: i64 = connection
            .query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs
                 WHERE dedupe_key = 'agent-resume-completion:resume-once'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!((messages, dispatches), (1, 1));
    }

    #[test]
    fn resume_notices_use_the_language_at_settlement_for_timers_and_commands() {
        let db = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&db).unwrap();
        let now = Utc::now().to_rfc3339();
        db.execute(
            "INSERT INTO discussions (id,title,agent,language,created_at,updated_at)
             VALUES ('room','Resume','Ollama','en',?1,?1)",
            [&now],
        )
        .unwrap();
        let command = quick_exec::QuickExecResult {
            status: QuickExecStatus::Passed,
            exit_code: Some(0),
            summary: "exec-output".into(),
            failed_tests: vec![],
            diagnostics: vec![],
            artifact: None,
            duration_ms: 157,
            stdout_bytes: 11,
            stderr_bytes: 0,
            findings_complete: true,
            build: None,
        };
        let spec = QuickExecSpec {
            binary: "git".into(),
            argv: vec![],
            cwd: std::env::temp_dir(),
            timeout_secs: Some(1),
            stdin: None,
            summariser: Summariser::for_command::<String>("git", &[]),
        };
        for (code, title, timer, summary) in [
            ("fr", "Reprise durable", "Réveil", "Résumé"),
            ("es-MX", "Reanudación", "programado", "Resumen"),
            ("zh_CN", "恢复", "定时", "摘要"),
            ("en", "Durable resume", "Scheduled", "Summary"),
            ("de", "Durable resume", "Scheduled", "Summary"),
        ] {
            for result in [None, Some(&command)] {
                let id = format!("{code}-{}", result.is_some());
                crate::db::agent_jobs::create(
                    &db,
                    crate::db::agent_jobs::NewAgentResumeJob {
                        id: &id,
                        discussion_id: "room",
                        target_agent: &AgentType::Ollama,
                        source_dispatch_job_id: None,
                        task_execution_id: None,
                        quick_exec_id: None,
                        kind: if result.is_some() {
                            AgentResumeJobKind::Command
                        } else {
                            AgentResumeJobKind::Wake
                        },
                        dedupe_key: &id,
                        reason: "external-state",
                        command_spec: result.map(|_| &spec),
                        scheduled_at: Utc::now(),
                        chain_depth: 0,
                        wake_budget: 3,
                    },
                )
                .unwrap();
                let job = crate::db::agent_jobs::claim(&db, &id).unwrap().unwrap();
                db.execute("UPDATE discussions SET language=?1 WHERE id='room'", [code])
                    .unwrap();
                settle_and_dispatch(&db, &job, result).unwrap().unwrap();
                let (body, author): (String, String) = db
                    .query_row(
                        "SELECT content, author_pseudo FROM messages WHERE id=?1",
                        [format!("agent-resume-result:{id}")],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .unwrap();
                for part in [
                    title,
                    &id,
                    "external-state",
                    if result.is_some() { summary } else { timer },
                ] {
                    assert!(body.contains(part), "{code}: {body}");
                }
                assert!(
                    author.to_lowercase().contains(&title.to_lowercase()),
                    "{author}"
                );
                if result.is_some() {
                    for part in ["Passed", "157", "exec-output"] {
                        assert!(body.contains(part), "{body}");
                    }
                }
            }
        }
    }

    #[test]
    fn twelve_legacy_timers_dispatch_once_without_swallowing_media_or_other_turns() {
        use crate::db::{agent_dispatch, agent_jobs};
        let db = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&db).unwrap();
        let now = Utc::now().to_rfc3339();
        db.execute(
            "INSERT INTO discussions (id,title,agent,language,created_at,updated_at,next_message_seq)
                    VALUES ('room','Wake','Ollama','en',?1,?1,3)",
            [&now],
        )
        .unwrap();
        for (i, id) in ["turn", "other"].iter().enumerate() {
            db.execute(
                "INSERT INTO messages (id,discussion_id,role,content,timestamp,sort_order,received_at)
                 VALUES (?1,'room','User','check',?2,?3,?2)",
                rusqlite::params![id, now, i as i64 + 1],
            ).unwrap();
            agent_dispatch::enqueue(
                &db,
                agent_dispatch::NewAgentDispatchJob {
                    id,
                    discussion_id: "room",
                    trigger_message_id: id,
                    trigger_sort_order: i as i64 + 1,
                    dedupe_key: id,
                    agent_override: None,
                    chain_prompt_ids: &[],
                    batch_item: None,
                    group_id: None,
                    group_concurrency_limit: None,
                },
            )
            .unwrap();
            db.execute(
                "UPDATE agent_dispatch_jobs SET status='Completed' WHERE id=?1",
                [id],
            )
            .unwrap();
        }
        let add = |id: &str, turn: &str, agent: &AgentType| {
            let caller = NativeAgentJobCaller {
                discussion_id: "room",
                agent_type: agent,
                source_dispatch_job_id: Some(turn),
                workspace_root: None,
            };
            agent_jobs::create(
                &db,
                agent_jobs::NewAgentResumeJob {
                    id,
                    discussion_id: "room",
                    target_agent: agent,
                    source_dispatch_job_id: Some(turn),
                    task_execution_id: None,
                    quick_exec_id: None,
                    kind: AgentResumeJobKind::Wake,
                    dedupe_key: &scoped_dedupe(&caller, id).unwrap(),
                    reason: "check",
                    command_spec: None,
                    scheduled_at: Utc::now() - Duration::seconds(1),
                    chain_depth: 0,
                    wake_budget: 3,
                },
            )
            .unwrap();
        };
        for n in 1..=12 {
            add(&format!("v{n}"), "turn", &AgentType::Ollama);
        }
        add("media-wake:1", "turn", &AgentType::Ollama);
        add("media-wake:2", "turn", &AgentType::Ollama);
        add("next-turn", "other", &AgentType::Ollama);
        add("other-agent", "turn", &AgentType::LiteLlm);
        db.execute(
            "UPDATE agent_dispatch_jobs SET status='Running' WHERE id='turn'",
            [],
        )
        .unwrap();
        let runnable = agent_jobs::list_runnable_ids(&db, 32).unwrap();
        assert_eq!(runnable.len(), 3);
        assert!(runnable
            .iter()
            .all(|id| id.starts_with("media-wake:") || id == "next-turn"));
        assert!(agent_dispatch::mark_completed(&db, "turn").unwrap());
        let mut fired = Vec::new();
        for id in agent_jobs::list_runnable_ids(&db, 32).unwrap() {
            if let Some(job) = agent_jobs::claim_unless_batch_stopped(&db, &id).unwrap() {
                assert!(settle_and_dispatch(&db, &job, None).unwrap().is_some());
                fired.push(id);
            }
        }
        assert_eq!(fired.iter().filter(|id| id.starts_with('v')).count(), 1);
        for id in ["media-wake:1", "media-wake:2", "next-turn", "other-agent"] {
            assert!(fired.iter().any(|f| f == id), "{fired:?}");
        }
        assert_eq!(fired.len(), 5);
        assert!(agent_jobs::list_active_for_discussion(&db, "room")
            .unwrap()
            .is_empty());
    }
}
