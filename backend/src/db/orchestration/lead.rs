//! KT-2687. Leadership belongs to one member of the parent room. A transfer
//! changes neither the assignment nor the worker's dispatch or recovery state.
use super::{agent_type_from_db, agent_type_to_db, get_task_execution};
use crate::models::{AgentType, ExecutionLead, MessageTarget, MessageTargetKind, TaskExecution};
use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

const LEASE_SECS: i64 = 3600;

pub fn current(conn: &Connection, id: &str) -> Result<Option<ExecutionLead>> {
    let row = conn
        .query_row(
            "SELECT e.lead_agent_type, e.principal_cli_session_id, e.lead_generation,
                max(e.lead_lease_until, coalesce(unixepoch(s.last_seen) + ?2, 0))
         FROM task_executions e LEFT JOIN discussion_sessions s ON s.id = e.principal_cli_session_id
         WHERE e.id = ?1 AND e.lead_agent_type IS NOT NULL",
            params![id, LEASE_SECS],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, u32>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((agent, session, generation, deadline)) = row else {
        return Ok(None);
    };
    let agent = agent_type_from_db(&agent)?;
    let target = match session {
        Some(id) => MessageTarget::cli(agent, id),
        None => MessageTarget::agent(agent),
    };
    Ok(Some(ExecutionLead {
        target,
        generation,
        lease_until: DateTime::from_timestamp(deadline, 0).context("invalid lead lease")?,
    }))
}

pub fn version(execution: &TaskExecution, lead: Option<&ExecutionLead>) -> String {
    let time = execution.updated_at.to_rfc3339();
    match lead {
        Some(lead) => format!("{time}/{}", lead.generation),
        None => time,
    }
}

/// Call after checking room membership. Unowned legacy executions keep the
/// existing room policy until the first transfer.
pub fn permits(
    conn: &Connection,
    id: &str,
    session: Option<i64>,
    agent: &AgentType,
) -> Result<bool> {
    Ok(current(conn, id)?.is_none_or(|lead| {
        lead.target.cli_session_id == session && lead.target.agent_type == *agent
    }))
}

/// Launch retries must never reclaim the execution from a later leader.
pub fn record_launch(conn: &Connection, id: &str, target: &MessageTarget) -> Result<()> {
    conn.execute(
        "UPDATE task_executions SET lead_agent_type = ?2, principal_cli_session_id = ?3,
            lead_generation = 1, lead_lease_until = unixepoch() + ?4
         WHERE id = ?1 AND lead_agent_type IS NULL AND principal_cli_session_id IS NULL
           AND status NOT IN ('Done','Failed','Cancelled')",
        params![
            id,
            agent_type_to_db(&target.agent_type),
            target.cli_session_id,
            LEASE_SECS
        ],
    )?;
    Ok(())
}

pub fn renew(conn: &Connection, id: &str, session: Option<i64>, agent: &AgentType) -> Result<()> {
    conn.execute(
        "UPDATE task_executions SET lead_lease_until = unixepoch() + ?4
         WHERE id = ?1 AND lead_agent_type = ?2 AND principal_cli_session_id IS ?3
           AND lead_lease_until < unixepoch() + ?4 - 60 AND status NOT IN ('Done','Failed','Cancelled')",
        params![id, agent_type_to_db(agent), session, LEASE_SECS],
    )?;
    Ok(())
}

/// Only a current member may take the lead. Explicit transfers can address
/// the configured room agent or a provider actually running in the room.
fn member(conn: &Connection, room: &str, target: &MessageTarget) -> Result<bool> {
    if target.connection_id.is_some() || target.tier.is_some() {
        return Ok(false);
    }
    match (target.kind, target.cli_session_id) {
        (MessageTargetKind::Cli, Some(id)) => Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM discussion_sessions WHERE id=?1 AND disc_id=?2
                AND agent_type=?3 AND status='active')",
            params![id, room, agent_type_to_db(&target.agent_type)],
            |r| r.get(0),
        )?),
        (MessageTargetKind::DiscussionAgent | MessageTargetKind::Agent, None) => {
            Ok((!crate::db::discussions::disc_is_no_agent(conn, room)?
                && crate::db::discussions::get_discussion_agent(conn, room)?.as_ref()
                    == Some(&target.agent_type))
                || running(conn, room, &target.agent_type)?)
        }
        _ => Ok(false),
    }
}

fn running(conn: &Connection, room: &str, agent: &AgentType) -> Result<bool> {
    Ok(
        crate::db::agent_dispatch::rooms_with_running_turn(conn, Some(agent))?
            .iter()
            .any(|id| id == room),
    )
}

fn can_recover(conn: &Connection, room: &str, lead: &ExecutionLead) -> Result<bool> {
    let left = match lead.target.cli_session_id {
        Some(session) => !conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM discussion_sessions WHERE id=?1 AND disc_id=?2 AND status <> 'left')",
            params![session, room], |r| r.get::<_, bool>(0),
        )?,
        None => false,
    };
    if !left && lead.lease_until > Utc::now() {
        return Ok(false);
    }
    // A long command need not have written anything to the room recently.
    let command: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_resume_jobs WHERE discussion_id=?1
          AND kind='Command' AND status='Running')",
        [room],
        |r| r.get(0),
    )?;
    Ok(!command && !running(conn, room, &lead.target.agent_type)?)
}

fn same(a: &MessageTarget, b: &MessageTarget) -> bool {
    a.agent_type == b.agent_type && a.cli_session_id == b.cli_session_id
}

pub fn worker(conn: &Connection, exec: &TaskExecution, target: &MessageTarget) -> Result<bool> {
    let Some(id) = target.cli_session_id else {
        return Ok(exec.worker_cli_session_id.is_none()
            && exec.worker_agent_type.as_deref()
                == Some(agent_type_to_db(&target.agent_type).as_str()));
    };
    Ok(exec.worker_cli_session_id == Some(id)
        || conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_execution_assignment_events
            WHERE task_execution_id=?1 AND worker_cli_session_id=?2)
            OR EXISTS(SELECT 1 FROM task_execution_events e JOIN discussion_sessions s
                ON s.session_id=e.actor_session_id
                WHERE e.task_execution_id=?1 AND s.id=?2 AND e.action='review_requested')",
            params![exec.id, id],
            |r| r.get::<_, bool>(0),
        )?)
}

fn name(target: &MessageTarget) -> String {
    let agent = agent_type_to_db(&target.agent_type);
    match target.cli_session_id {
        Some(id) => format!("{agent} #{id}"),
        None => agent,
    }
}

#[derive(Debug)]
pub enum Change {
    Moved,
    Refused(&'static str),
}

/// Read and compare under a writer lock. Room notices and the new generation
/// commit together. The caller has already proved its identity to the transport.
pub fn handover(
    conn: &Connection,
    id: &str,
    room: &str,
    caller: &MessageTarget,
    expected: &str,
    to: Option<&MessageTarget>,
) -> Result<Change> {
    let tx = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)?;
    let exec = get_task_execution(&tx, id)?
        .filter(|e| e.parent_discussion_id == room)
        .context("execution not found or caller is not a party")?;
    if !member(&tx, room, caller)? {
        bail!("execution not found or caller is not a party");
    }
    let old = current(&tx, id)?;
    if version(&exec, old.as_ref()) != expected {
        return Ok(Change::Refused("version_changed"));
    }
    if exec.status.is_terminal() {
        return Ok(Change::Refused("run_finished"));
    }
    let next = to.unwrap_or(caller);
    if !member(&tx, room, next)? {
        return Ok(Change::Refused("target_not_in_room"));
    }
    if worker(&tx, &exec, next)? || worker(&tx, &exec, caller)? {
        return Ok(Change::Refused("worker_cannot_lead"));
    }
    if let Some(lead) = &old {
        if to.is_some() && !same(&lead.target, caller) {
            return Ok(Change::Refused("not_leader"));
        }
        if same(&lead.target, next) {
            return Ok(Change::Refused("already_leader"));
        }
        if to.is_none() && !can_recover(&tx, room, lead)? {
            return Ok(Change::Refused("leader_active"));
        }
    }
    let changed = tx.execute(
        "UPDATE task_executions SET principal_cli_session_id = ?2, lead_agent_type = ?3,
            lead_generation = lead_generation + 1, lead_lease_until = unixepoch() + ?4
         WHERE id = ?1 AND lead_generation = ?5",
        params![
            id,
            next.cli_session_id,
            agent_type_to_db(&next.agent_type),
            LEASE_SECS,
            old.as_ref().map_or(0, |lead| lead.generation)
        ],
    )?;
    if changed != 1 {
        return Ok(Change::Refused("version_changed"));
    }
    let discussion =
        crate::db::discussions::get_discussion(&tx, room)?.context("missing parent")?;
    let lang = crate::core::room_lang::RoomLang::from_code(&discussion.language);
    let from = name(old.as_ref().map_or(caller, |lead| &lead.target));
    let now = name(next);
    let content = lang.pick(
        format!("Pilotage de {id} transféré de {from} à {now}. Le worker reste en place."),
        format!("{now} takes over run {id} from {from}. The worker stays assigned."),
        format!("{now} toma el relevo de {from} en {id}. El worker sigue asignado."),
        format!("{now} 从 {from} 接管运行 {id}。工作代理保持不变。"),
    );
    let message = crate::core::orchestration_messages::orchestrator_message(
        uuid::Uuid::new_v4().to_string(),
        content,
    );
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        &tx,
        room,
        &message,
        std::slice::from_ref(next),
        &[],
        None,
    )?;
    tx.commit()?;
    Ok(Change::Moved)
}
