//! KT-1828 — paused work belongs to its owner in the in-progress list.
//! Read the checkpoint, never the translated notice. Raw provider errors may
//! contain parts of a prompt and must not be sent to the bell.

use super::*;
use crate::api::orchestration::{self, RATE_LIMIT_WAIT_PREFIX};
use crate::core::agent_fallback::display_name;
use crate::models::{ActiveRunSummary, ActivityQuota, CampaignWorkerSelection, QuotaParkReason};
use crate::workflows::quota_wait::{announced_reset, is_quota_refusal, waiting_leaf};
use anyhow::{ensure, Context};
use axum::extract::Path;
use rusqlite::{params, OptionalExtension};

pub(super) struct PausedSource;

impl ActivitySource for PausedSource {
    fn name(&self) -> &'static str {
        "quota_pauses"
    }

    fn collect(&self, ctx: &ActivityContext<'_>) -> Result<Vec<ActivityRow>> {
        let mut rows = Vec::new();
        turns(ctx, &mut rows)?;
        parked_workers(ctx, &mut rows)?;
        audits(ctx, &mut rows)?;
        Ok(rows)
    }
}

/// A refused reply has no checkpoint that ends it: past this delay nobody waits
/// for it any more, and the discussion itself still offers the retry.
const TURN_KEPT: chrono::Duration = chrono::Duration::hours(24);

fn provider_name(raw: String) -> String {
    crate::db::agent_values::parse_agent_type(&raw)
        .map(|agent| display_name(&agent).to_owned())
        .unwrap_or(raw)
}

// Batch steps have no step_agent. The result names the child batch whose
// items were all refused. Verify its parent before reading the item target.
fn batch_target(conn: &Connection, parent: &str, output: &str) -> Option<(String, Option<String>)> {
    let envelope: serde_json::Value = serde_json::from_str(output).ok()?;
    let batch = envelope.pointer("/data/batch_run_id")?.as_str()?;
    conn.query_row(
        "SELECT COALESCE(c.display_name,d.agent),d.model FROM workflow_runs b
        JOIN discussions d ON d.workflow_run_id=b.id
        LEFT JOIN external_api_connections c ON c.id=d.connection_id
        WHERE b.id=?1 AND b.parent_run_id=?2 ORDER BY d.created_at,d.id LIMIT 1",
        params![batch, parent],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .optional()
    .ok()
    .flatten()
}

pub(super) fn workflow(conn: &Connection, run: &ActiveRunSummary, row: &mut ActivityRow) {
    let Some(wait) = &run.quota else { return };
    // A sub-workflow's wait sits on its parent. Only the leaf knows which
    // model actually ran. Keep the parent actionable even with an old pin.
    let saved = crate::db::workflows::get_run(conn, &run.run_id)
        .ok()
        .flatten();
    let leaf = saved
        .as_ref()
        .and_then(|root| waiting_leaf(conn, root.clone()).ok());
    let step = leaf
        .as_ref()
        .map(|leaf| &leaf.run)
        .or(saved.as_ref())
        .and_then(|run| run.step_results.last());
    let agent = step
        .and_then(|s| s.step_agent.as_ref())
        .or_else(|| leaf.as_ref().map(|l| &l.step.agent))
        .or(wait.agent.as_ref());
    let (provider, model) = match agent {
        Some(agent) => (
            Some(display_name(agent).to_owned()),
            step.and_then(|s| s.step_model.clone()),
        ),
        None => step
            .and_then(|s| batch_target(conn, &run.run_id, &s.output))
            .map(|(provider, model)| (Some(provider_name(provider)), model))
            .unwrap_or_default(),
    };
    // Only a resolvable agent leaf can be probed by the quota sweep.
    let rechecking = leaf.is_some()
        && wait.wake_at.is_none()
        && wait.parked == Some(QuotaParkReason::NoResetTime);
    row.quota = Some(ActivityQuota {
        provider,
        model,
        reset_at: wait.reset_at,
        rechecking,
    });
    row.wake_at = wait.wake_at;
    if wait.wake_at.is_none() && !rechecking {
        for action in &mut row.actions {
            action.kind = ActivityActionKind::Resume;
        }
    }
    if !wait.step_name.is_empty() {
        row.detail = Some(wait.step_name.clone());
    }
}

// An interrupted HTTP answer keeps its text on the Agent message. The
// terminal status and tool count live on a separate System card. Only the
// card for this dispatch can establish that a retry has no tools to repeat.
#[derive(serde::Deserialize)]
struct TurnFailure {
    kind: String,
    retry_dispatch_id: String,
    status: Option<u16>,
    tool_rounds: Option<u64>,
    summary: String,
    detail: String,
}

fn turn_failure(content: Option<String>, id: &str) -> Option<TurnFailure> {
    let content = content?;
    let payload = content.strip_prefix("[kronn:agent-error]\n")?;
    let card: TurnFailure = serde_json::from_str(payload).ok()?;
    (card.kind == "agent_error" && card.retry_dispatch_id == id).then_some(card)
}

fn turns(ctx: &ActivityContext<'_>, rows: &mut Vec<ActivityRow>) -> Result<()> {
    // A subsequent turn on the same target supersedes a failure. Compare
    // dispatch identity, not just discussion, for a multi-agent prompt.
    // A worker or batch owns its own recovery and must never be replayed as
    // an ordinary turn. An archived discussion is no longer active work.
    let mut stmt = ctx.conn.prepare(
        "SELECT j.id, j.discussion_id, d.title, p.name, j.created_at, j.updated_at,
                j.failure_kind, j.last_error,
                COALESCE(c.display_name, m.agent_type, CASE WHEN json_valid(j.agent_override_json)
                    THEN json_extract(j.agent_override_json,'$') END, d.agent),
                COALESCE(m.model, CASE WHEN j.agent_override_json IS NULL
                    AND j.connection_id IS d.connection_id AND COALESCE(m.agent_type,d.agent)=d.agent THEN d.model END), m.content
         FROM agent_dispatch_jobs j
         JOIN discussions d ON d.id = j.discussion_id
         LEFT JOIN projects p ON p.id = d.project_id
         LEFT JOIN external_api_connections c ON c.id = j.connection_id
         LEFT JOIN messages m ON m.id = (
           SELECT id FROM messages WHERE discussion_id=j.discussion_id AND agent_dispatch_job_id = j.id AND role = 'System'
           ORDER BY sort_order DESC LIMIT 1)
         WHERE j.status = 'Failed' AND d.archived = 0 AND j.group_id IS NULL
           AND (j.failure_kind IN ('quota_exhausted','rate_limit')
                OR (j.last_error IS NOT NULL AND j.failure_kind IS NULL))
           AND NOT EXISTS (SELECT 1 FROM task_executions e
                           WHERE e.sub_discussion_id = j.discussion_id OR e.dispatch_job_id = j.id)
           AND NOT EXISTS (SELECT 1 FROM agent_dispatch_jobs n
                           WHERE n.discussion_id = j.discussion_id AND n.rowid > j.rowid
                            AND (substr(n.dedupe_key, 1, length(j.id)+7) = 'retry:' || j.id || ':'
                             OR (n.agent_override_json IS j.agent_override_json AND n.connection_id IS j.connection_id)))")?;
    let mut found = stmt.query([])?;
    while let Some(item) = found.next()? {
        let kind: Option<String> = item.get(6)?;
        let error = item.get::<_, Option<String>>(7)?.unwrap_or_default();
        let id: String = item.get(0)?;
        let card = turn_failure(item.get(10)?, &id);
        let limited = card.as_ref().is_some_and(|c| c.status == Some(429));
        if kind.is_none() && !limited && !is_quota_refusal(&error) {
            continue;
        }
        let refused_at = parse_stored(item.get(5)?)
            .or(parse_stored(item.get(4)?))
            .unwrap_or(ctx.now);
        let reset_at = announced_reset(&error, refused_at).or_else(|| {
            let card = card.as_ref()?;
            announced_reset(&card.summary, refused_at)
                .or_else(|| announced_reset(&card.detail, refused_at))
        });
        if reset_at.unwrap_or(refused_at).max(refused_at) + TURN_KEPT < ctx.now {
            continue;
        }
        let discussion: String = item.get(1)?;
        let mut resume = action(
            "resume_agent_turn",
            ActivityActionKind::Resume,
            &[("discussion_id", &discussion), ("dispatch_id", &id)],
        );
        if let Some(rounds) = card.and_then(|card| card.tool_rounds) {
            resume.args.insert("tool_rounds".into(), rounds.to_string());
        }
        let mut row = running_row(
            "agent_dispatch_jobs",
            &id,
            "agent_turn",
            ActivityState::Paused,
            item.get(2)?,
            parse_stored(item.get(4)?).unwrap_or(ctx.now),
            Some(link(ActivityLinkTarget::Discussion, &discussion, None)),
            vec![resume],
        );
        row.project_name = item.get(3)?;
        row.quota = Some(ActivityQuota {
            provider: item.get::<_, Option<String>>(8)?.map(provider_name),
            model: item.get(9)?,
            reset_at,
            rechecking: false,
        });
        rows.push(row);
    }
    Ok(())
}

fn audits(ctx: &ActivityContext<'_>, rows: &mut Vec<ActivityRow>) -> Result<()> {
    // Mirror list_recent's tie-break and the launch endpoint's latest-run
    // check. Skip a carried step the human has already accepted.
    let mut stmt = ctx.conn.prepare(
        "SELECT a.id, a.project_id, p.name, a.started_at, a.agent_type, a.model, c.display_name, a.kind
         FROM audit_runs a JOIN projects p ON p.id = a.project_id
         LEFT JOIN external_api_connections c ON c.id = a.connection_id
         WHERE a.status = 'Interrupted'
         AND a.id = (SELECT id FROM audit_runs WHERE project_id = a.project_id
                     ORDER BY started_at DESC, rowid DESC LIMIT 1)")?;
    let mut found = stmt.query([])?;
    while let Some(item) = found.next()? {
        let id: String = item.get(0)?;
        let project: String = item.get(1)?;
        if crate::models::AuditKind::from_label(&item.get::<_, String>(7)?).is_none() {
            continue;
        }
        if ctx
            .audits
            .iter()
            .any(|a| a.project_id == project && a.phase != "done")
        {
            continue;
        }
        let steps = crate::db::audit_runs::list_audit_steps(ctx.conn, &id)?;
        let mut cut = steps
            .iter()
            .filter(|s| !s.cli_success && s.accepted_at.is_none())
            .filter_map(|s| {
                s.step_warning
                    .as_deref()
                    .filter(|error| is_quota_refusal(error))
                    .map(|error| (s, error))
            });
        let Some((step, error)) = cut.next() else {
            continue;
        };
        let agent: String = item.get(4)?;
        let mut row = running_row(
            "audit_tracker",
            &project,
            "audit",
            ActivityState::Paused,
            item.get(2)?,
            parse_stored(item.get(3)?).unwrap_or(ctx.now),
            Some(link(ActivityLinkTarget::Project, &project, None)),
            vec![action(
                "resume_audit",
                ActivityActionKind::Resume,
                &[("project_id", &project), ("run_id", &id), ("agent", &agent)],
            )],
        );
        row.detail = Some(step.file_label.clone());
        row.quota = Some(ActivityQuota {
            provider: item
                .get::<_, Option<String>>(6)?
                .or_else(|| Some(provider_name(agent))),
            model: item.get(5)?,
            reset_at: std::iter::once((step, error))
                .chain(cut)
                .filter_map(|(step, error)| {
                    announced_reset(error, step.ended_at.unwrap_or(step.started_at))
                })
                .max(),
            rechecking: false,
        });
        rows.push(row);
    }
    Ok(())
}

pub(super) fn short_wait(error: &str) -> bool {
    error.starts_with(RATE_LIMIT_WAIT_PREFIX)
}

pub(super) fn waiting_worker(
    row: &mut ActivityRow,
    id: &str,
    job: &str,
    provider: Option<String>,
    model: Option<String>,
    wake: Option<DateTime<Utc>>,
) {
    row.state = ActivityState::Paused;
    row.wake_at = wake;
    row.quota = Some(ActivityQuota {
        provider: provider.map(provider_name),
        model,
        reset_at: wake,
        rechecking: wake.is_none(),
    });
    row.actions.insert(
        0,
        action(
            "resume_worker",
            ActivityActionKind::ResumeNow,
            &[("execution_id", id), ("dispatch_id", job)],
        ),
    );
}

// The reset and provider-probe sweeps share these eligibility conditions.
const WORKER: &str = "FROM task_executions e
    JOIN planning_tasks t ON t.id=e.task_id
    JOIN orchestration_runs o ON o.id=e.orchestration_run_id
    LEFT JOIN projects p ON p.id=o.project_id
    LEFT JOIN agent_dispatch_jobs j ON j.id=e.dispatch_job_id
    LEFT JOIN external_api_connections c ON c.id=e.worker_connection_id
    LEFT JOIN provider_quota_generations g ON g.provider=e.worker_agent_type
    LEFT JOIN task_execution_recovery r ON r.task_execution_id=e.id
    WHERE e.worker_target_kind IN ('agent','discussion_agent')
      AND e.dispatch_job_id IS NOT NULL AND t.status NOT IN ('done','archived')
      AND o.control_state='running' AND o.status='active'";
const ESCALATED: &str = "e.status='Escalated' AND r.recovery_action='await_human'
    AND r.recovery_reason = 'quota_exhausted:' || e.worker_agent_type";

// KT-2107 records a short refusal with no fallback on the failed dispatch.
// Only a pending resume_worker checkpoint can still consume it.
const INTERRUPTED: &str = "e.status='Interrupted' AND r.pending=1 AND r.recovery_action='resume_worker'
    AND j.status='Failed' AND (j.failure_kind IN ('rate_limit','quota_exhausted')
      OR instr(j.last_error,'task worker refused by its provider: failure_kind=rate_limit;')=1
      OR instr(j.last_error,'task worker refused by its provider: failure_kind=quota_exhausted;')=1)";

fn worker_reset(error: &str, at: DateTime<Utc>) -> Option<DateTime<Utc>> {
    announced_reset(error, at).or_else(|| {
        let (_, rest) = error.split_once(" announced reset ")?;
        let (stamp, _) = rest.split_once(" UTC;")?;
        chrono::NaiveDateTime::parse_from_str(stamp, "%Y-%m-%d %H:%M")
            .ok()
            .map(|t| t.and_utc())
    })
}

fn parked_workers(ctx: &ActivityContext<'_>, rows: &mut Vec<ActivityRow>) -> Result<()> {
    let mut stmt = ctx.conn.prepare(&format!(
        "SELECT e.id,e.task_id,t.task_number,t.title,e.created_at,p.name,e.dispatch_job_id,
                COALESCE(c.display_name,e.worker_agent_type),COALESCE(e.worker_served_model,e.worker_model),
                g.reset_at,e.status,j.last_error,j.updated_at
         {WORKER} AND (({ESCALATED}) OR ({INTERRUPTED}))"
    ))?;
    let mut found = stmt.query([])?;
    while let Some(item) = found.next()? {
        let id: String = item.get(0)?;
        let task: String = item.get(1)?;
        let number: i64 = item.get(2)?;
        let title: String = item.get(3)?;
        let job: String = item.get(6)?;
        let mut row = running_row(
            "task_executions",
            &id,
            "task_worker",
            ActivityState::Paused,
            format!("KT-{number} · {title}"),
            parse_stored(item.get(4)?).unwrap_or(ctx.now),
            Some(link(ActivityLinkTarget::PlanningTask, &task, None)),
            vec![],
        );
        row.project_name = item.get(5)?;
        let interrupted = item.get::<_, String>(10)? == "Interrupted";
        waiting_worker(
            &mut row,
            &id,
            &job,
            item.get(7)?,
            item.get(8)?,
            parse_stored(item.get(9)?),
        );
        if interrupted {
            row.wake_at = None;
            row.actions[0].kind = ActivityActionKind::Resume;
            if let Some(quota) = &mut row.quota {
                quota.rechecking = false;
                let at = parse_stored(item.get(12)?).unwrap_or(row.started_at);
                quota.reset_at =
                    worker_reset(&item.get::<_, Option<String>>(11)?.unwrap_or_default(), at);
            }
        }
        rows.push(row);
    }
    Ok(())
}

pub(super) enum WorkerWake {
    Advanced,
    Resume,
    Reassign(CampaignWorkerSelection),
}

// Short waits already have a durable dispatch. Advance only that pending
// dispatch, atomically consuming its wait marker. For a hard refusal, derive
// the entire selection from the saved worker, never from the browser.
pub(super) fn prepare_worker(conn: &Connection, id: &str, job: &str) -> Result<WorkerWake> {
    let now = Utc::now().to_rfc3339();
    let changed = conn.execute(&format!(
        "UPDATE agent_dispatch_jobs SET available_at=?1,updated_at=?1,last_error=NULL
         WHERE id=?2 AND status='Pending' AND instr(last_error,?3)=1
           AND EXISTS(SELECT 1 {WORKER} AND e.id=?4 AND e.dispatch_job_id=?2 AND e.status='Working')"),
        params![now,job,RATE_LIMIT_WAIT_PREFIX,id])?;
    if changed == 1 {
        return Ok(WorkerWake::Advanced);
    }
    let interrupted: bool = conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 {WORKER} AND {INTERRUPTED} AND e.id=?1 AND e.dispatch_job_id=?2)"),
        params![id,job],|row| row.get(0))?;
    if interrupted {
        return Ok(WorkerWake::Resume);
    }
    let eligible: bool = conn.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 {WORKER} AND {ESCALATED} AND e.id=?1 AND e.dispatch_job_id=?2)"
        ),
        params![id, job],
        |row| row.get(0),
    )?;
    ensure!(eligible, "quota wait has moved on");
    let execution =
        crate::db::orchestration::get_task_execution(conn, id)?.context("worker gone")?;
    ensure!(
        execution.dispatch_job_id.as_deref() == Some(job),
        "dispatch has moved on"
    );
    Ok(WorkerWake::Reassign(CampaignWorkerSelection {
        target: orchestration::worker_target_from_execution(&execution)?,
        model: execution.worker_model,
        profile_id: execution.worker_profile_id,
    }))
}

async fn wake_worker(state: &AppState, id: String, job: String) -> Result<()> {
    let (execution, dispatch) = (id.clone(), job.clone());
    let selection = state
        .db
        .with_conn(move |conn| prepare_worker(conn, &execution, &dispatch))
        .await?;
    match selection {
        WorkerWake::Advanced => state.agent_dispatch_notify.notify_one(),
        WorkerWake::Resume => {
            let Json(response) =
                orchestration::resume_execution(State(state.clone()), Path(id)).await;
            ensure!(response.success, "worker resume refused");
        }
        WorkerWake::Reassign(selection) => {
            orchestration::reassign_native_execution_for_dispatch(
                state,
                &id,
                selection,
                "Resume after provider quota refusal",
                orchestration::ReassignCause::Human,
                Some(&job),
            )
            .await?;
        }
    }
    Ok(())
}

/// Operator-only. The dispatch id fences races against an automatic wake.
pub async fn resume_worker(
    State(state): State<AppState>,
    Path((id, job)): Path<(String, String)>,
) -> Json<ApiResponse<bool>> {
    Json(match wake_worker(&state, id, job).await {
        Ok(()) => ApiResponse::ok(true),
        Err(error) => {
            tracing::warn!(%error, "worker quota resume refused");
            ApiResponse::err_coded(
                ApiErrorCode::WorkerReassign,
                "Could not resume this worker. Refresh its status and try again.",
            )
        }
    })
}
