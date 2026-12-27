//! KT-2695 — a task's ticket in its project's own tracker, and taking a task.
use super::*;

/// How long a creation may stay `pending` before a retry looks for its ticket:
/// past it, the call that started it is gone.
const PENDING_SECS: i64 = 180;

/// What a caller does next about a task's ticket.
#[derive(Debug, Clone, PartialEq)]
pub enum TicketClaim {
    /// Nothing exists: this caller creates it, with this marker.
    Create {
        marker: String,
    },
    /// A creation whose answer was lost: look for the marker, never create.
    Find {
        marker: String,
    },
    /// Another call is creating it now.
    Busy,
    Linked(PlanningTicket),
}

pub fn ticket_of(conn: &Connection, task_id: &str) -> Result<Option<PlanningTicket>> {
    Ok(conn
        .query_row(
            "SELECT kind, state, ticket_key, url, error FROM planning_task_tickets WHERE task_id = ?1",
            [task_id],
            |row| {
                Ok(PlanningTicket {
                    kind: row.get(0)?,
                    state: row.get(1)?,
                    key: row.get(2)?,
                    url: row.get(3)?,
                    error: row.get(4)?,
                })
            },
        )
        .optional()?)
}

/// Decide, for one caller at a time, who creates the ticket. The write lock is
/// taken first, so two calls never both read « nothing exists ».
pub fn claim_ticket(conn: &Connection, task_id: &str, kind: &str) -> Result<TicketClaim> {
    let tx = NestableTx::begin_immediate(conn)?;
    let row: Option<(String, String, String)> = tx
        .query_row(
            "SELECT state, marker, updated_at FROM planning_task_tickets WHERE task_id = ?1",
            [task_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let now = Utc::now();
    let claim = match row {
        Some((state, _, _)) if state == "linked" => {
            TicketClaim::Linked(ticket_of(&tx, task_id)?.context("Ticket disappeared")?)
        }
        Some((state, _, at)) if state == "pending" && !stale(&at, now) => TicketClaim::Busy,
        Some((state, marker, _)) if state == "pending" || state == "uncertain" => {
            TicketClaim::Find { marker }
        }
        Some((_, marker, _)) => TicketClaim::Create { marker },
        None => TicketClaim::Create {
            marker: format!("kronn-{}", Uuid::new_v4().simple()),
        },
    };
    if let TicketClaim::Create { marker } | TicketClaim::Find { marker } = &claim {
        tx.execute(
            "INSERT INTO planning_task_tickets (task_id, kind, state, marker, updated_at)
             VALUES (?1, ?2, 'pending', ?3, ?4)
             ON CONFLICT(task_id) DO UPDATE SET kind = ?2, state = 'pending', error = NULL,
                 updated_at = ?4",
            params![task_id, kind, marker, now.to_rfc3339()],
        )?;
    }
    tx.commit()?;
    Ok(claim)
}

fn stale(at: &str, now: chrono::DateTime<Utc>) -> bool {
    chrono::DateTime::parse_from_rfc3339(at)
        .map(|at| (now - at.with_timezone(&Utc)).num_seconds() > PENDING_SECS)
        .unwrap_or(true)
}

/// Record how the creation ended. A linked ticket is also one of the task's links.
pub fn settle_ticket(
    conn: &Connection,
    task_id: &str,
    ticket: &PlanningTicket,
    actor: &PlanningActor,
) -> Result<()> {
    let tx = NestableTx::begin(conn)?;
    tx.execute(
        "UPDATE planning_task_tickets SET state = ?2, ticket_key = ?3, url = ?4, error = ?5,
             updated_at = ?6 WHERE task_id = ?1",
        params![
            task_id,
            ticket.state,
            ticket.key,
            ticket.url,
            ticket.error,
            Utc::now().to_rfc3339()
        ],
    )?;
    if let (Some(key), Some(url)) = (&ticket.key, &ticket.url) {
        tx.execute(
            "INSERT INTO planning_task_links (id, task_id, label, url, position)
             SELECT ?1, ?2, ?3, ?4,
                    (SELECT COALESCE(MAX(position), -1) + 1 FROM planning_task_links WHERE task_id = ?2)
              WHERE NOT EXISTS (SELECT 1 FROM planning_task_links WHERE task_id = ?2 AND url = ?4)",
            params![Uuid::new_v4().to_string(), task_id, key, url],
        )?;
        insert_event(
            &tx,
            task_id,
            "ticket_linked",
            actor,
            serde_json::json!({"kind": ticket.kind, "key": key, "url": url}),
        )?;
    }
    tx.commit()
}

/// Whether the tracker confirmed the last take: the reason stays readable until
/// a later one is confirmed.
pub fn note_ticket(conn: &Connection, task_id: &str, error: Option<&str>) -> Result<()> {
    conn.execute(
        "UPDATE planning_task_tickets SET error = ?2 WHERE task_id = ?1",
        params![task_id, error],
    )?;
    Ok(())
}

/// A task this caller now has, and what undoing that would restore.
#[derive(Debug, Clone)]
pub struct Taken {
    pub task: PlanningTaskDetail,
    /// It was already this caller's and in progress: nothing changed.
    pub already: bool,
    undo: Undo,
}

#[derive(Debug, Clone)]
struct Undo {
    assignee: PlanningAssigneeInput,
    /// The role the caller already had; `None` when it was not on the task.
    role: Option<Option<PlanningAssigneeRole>>,
    status: PlanningTaskStatus,
    updated_at: String,
}

/// Why a task cannot be taken. The wording names who has it.
#[derive(Debug)]
pub struct NotFree(pub String);

impl std::fmt::Display for NotFree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NotFree {}

/// Put the caller on a free task and start it, in one transaction: of two
/// callers, one gets it and the other is told who has it.
pub fn take_task(
    conn: &Connection,
    reference: &str,
    assignee: Option<PlanningAssigneeInput>,
    actor: &PlanningActor,
) -> Result<Taken> {
    let task_id = resolve_task_id(conn, reference)?;
    validate_actor(actor)?;
    let tx = NestableTx::begin_immediate(conn)?;
    let mut me = match assignee {
        Some(assignee) => assignee,
        None => actor_assignee(&tx, actor)?.context(
            "The acting agent is not a joined CLI session, so it cannot take a task for itself; \
             name the assignee (kind, agent_type, cli_session_id) instead",
        )?,
    };
    me.role = Some(PlanningAssigneeRole::Owner);
    let before = get_task(&tx, &task_id)?.context("Planning task not found")?;
    let summary = &before.summary;
    let mine = |other: &PlanningAssignee| {
        other.kind == me.kind
            && other.agent_type == me.agent_type
            && other.connection_id == me.connection_id
            && other.cli_session_id == me.cli_session_id
    };
    if let Some(other) = summary
        .assignees
        .iter()
        .find(|other| other.role != Some(PlanningAssigneeRole::Reviewer) && !mine(other))
    {
        let agent = crate::db::agent_values::format_agent_type(&other.agent_type);
        let who = match other.cli_ordinal {
            Some(ordinal) => format!("{agent} CLI {ordinal}"),
            None => agent.to_string(),
        };
        return Err(NotFree(format!("{} is already taken by {who}", summary.reference)).into());
    }
    match summary.status {
        PlanningTaskStatus::Done | PlanningTaskStatus::Archived => {
            return Err(NotFree(format!("{} is already closed", summary.reference)).into())
        }
        PlanningTaskStatus::Blocked => {
            return Err(NotFree(format!("{} is blocked", summary.reference)).into())
        }
        _ if summary.blocker_count > 0 => {
            return Err(NotFree(format!(
                "{} waits for {} other task(s)",
                summary.reference, summary.blocker_count
            ))
            .into())
        }
        _ => {}
    }
    let status = summary.status;
    // A reviewer who takes the task becomes its owner: that is a change.
    let already = status == PlanningTaskStatus::InProgress
        && summary
            .assignees
            .iter()
            .any(|a| mine(a) && a.role != Some(PlanningAssigneeRole::Reviewer));
    if !already {
        assign_within(&tx, &task_id, &me, actor, Some("take"))?;
        set_status(&tx, &task_id, PlanningTaskStatus::InProgress, actor)?;
    }
    let task = get_task(&tx, &task_id)?.context("Taken planning task disappeared")?;
    let updated_at = stamp(&tx, &task_id)?;
    tx.commit()?;
    Ok(Taken {
        task,
        already,
        undo: Undo {
            role: summary.assignees.iter().find(|a| mine(a)).map(|a| a.role),
            assignee: me,
            status,
            updated_at,
        },
    })
}

/// Give the task back, only when this take changed it and nothing did since.
pub fn undo_take(conn: &Connection, taken: &Taken, actor: &PlanningActor) -> Result<bool> {
    let task_id = &taken.task.summary.id;
    let tx = NestableTx::begin_immediate(conn)?;
    if taken.already || stamp(&tx, task_id)? != taken.undo.updated_at {
        return Ok(false);
    }
    let mut assignee = taken.undo.assignee.clone();
    if let Some(role) = taken.undo.role {
        assignee.role = role;
        assign_within(&tx, task_id, &assignee, actor, Some("take undone"))?;
    } else {
        unassign_task(
            &tx,
            task_id,
            &UnassignPlanningTaskRequest {
                assignee: Some(assignee),
                actor: actor.clone(),
            },
        )?;
    }
    set_status(&tx, task_id, taken.undo.status, actor)?;
    tx.commit()?;
    Ok(true)
}

fn stamp(conn: &Connection, task_id: &str) -> Result<String> {
    Ok(conn.query_row(
        "SELECT updated_at FROM planning_tasks WHERE id = ?1",
        [task_id],
        |row| row.get(0),
    )?)
}

fn set_status(
    conn: &Connection,
    task_id: &str,
    status: PlanningTaskStatus,
    actor: &PlanningActor,
) -> Result<()> {
    let request: UpdatePlanningTaskRequest =
        serde_json::from_value(serde_json::json!({"status": status, "actor": actor}))?;
    update_task_as(conn, task_id, &request, false)?;
    Ok(())
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "tickets_tests.rs"]
mod tests;
