//! Integration validations share the first-build queue (KT-1635).
use super::{backend_actor, Database, ProvisionError};
use crate::core::build_queue::Ticket;
use crate::models::{TaskExecutionProgress, TaskExecutionProgressPhase, TaskExecutionStatus};
use rusqlite::OptionalExtension;
use serde_json::json;
use std::time::{Duration, Instant};

/// Where a validation that has to queue for a host build slot says so
/// (KT-1635): the execution's event journal, which its progress reads.
struct ValidationQueueJournal<'a> {
    db: &'a Database,
    exec_id: &'a str,
}

impl ValidationQueueJournal<'_> {
    async fn record(&self, changes: serde_json::Value) {
        let id = self.exec_id.to_string();
        if let Err(error) = self
            .db
            .with_conn(move |conn| {
                crate::db::orchestration::record_validation_build_queue(
                    conn,
                    &id,
                    changes,
                    &backend_actor(),
                )
            })
            .await
        {
            tracing::warn!(execution_id = %self.exec_id, %error, "validation build queue not journalled");
        }
    }
}

/// Take one slot per pending validation. A queue timeout is an infrastructure
/// error: it neither launches outside the budget nor records a failed test.
pub async fn take(
    db: &Database,
    exec_id: &str,
    ticket: Ticket,
    bound: Duration,
) -> Result<Ticket, ProvisionError> {
    let journal = ValidationQueueJournal { db, exec_id };
    let start = Instant::now();
    let mut queued = false;
    let wait = ticket.wait(|reason| {
        queued = true;
        journal.record(json!({"state": "queued", "reason": reason}))
    });
    let acquired = tokio::time::timeout(bound, wait).await;
    if queued {
        let state = match &acquired {
            Ok(Ok(_)) => "acquired",
            Ok(Err(_)) => "failed",
            Err(_) => "timed_out",
        };
        journal
            .record(json!({"state": state, "waited_ms": start.elapsed().as_millis()}))
            .await;
    }
    let slot = acquired
        .map_err(|_| {
            ProvisionError::Internal("host build queue: validation wait timed out".into())
        })?
        .map_err(|error| ProvisionError::Internal(format!("host build queue: {error}")))?;
    if queued {
        // Cancellation may have won while the validation waited for a slot.
        let id = exec_id.to_owned();
        let validating = db
            .with_read_conn(move |conn| {
                Ok(crate::db::orchestration::get_task_execution(conn, &id)?
                    .is_some_and(|exec| exec.status == TaskExecutionStatus::Validating))
            })
            .await
            .map_err(|error| ProvisionError::Internal(error.to_string()))?;
        if !validating {
            return Err(ProvisionError::Internal(
                "validation no longer pending".into(),
            ));
        }
    }
    Ok(slot)
}

pub(super) fn show_wait(
    conn: &rusqlite::Connection,
    id: &str,
    progress: &mut TaskExecutionProgress,
) -> anyhow::Result<()> {
    let latest: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT created_at, CASE WHEN json_extract(changes_json, '$.state') = 'queued'
                           THEN json_extract(changes_json, '$.reason') END
         FROM task_execution_events WHERE task_execution_id = ?1
           AND (action = ?2 OR to_status = 'Validating')
         ORDER BY rowid DESC LIMIT 1",
            rusqlite::params![
                id,
                crate::db::orchestration::VALIDATION_BUILD_QUEUE_EVENT_ACTION
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    // The old worker dispatch can still say Pending after delivery. Only
    // the validation's own wait determines whether it is queued now.
    progress.queue_position = None;
    progress.queued_since = None;
    if let Some((at, Some(reason))) = latest {
        progress.phase = TaskExecutionProgressPhase::Queued;
        progress.reason = Some(reason);
        progress.queued_since = at.parse().ok();
    } else if progress.phase == TaskExecutionProgressPhase::Queued {
        progress.phase = TaskExecutionProgressPhase::ToolActivity;
        progress.reason = Some("validating".into());
    }
    Ok(())
}
