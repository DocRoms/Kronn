//! What a finished audit still waits for, as rows of the bell (KT-2724).

use super::run_state::repo_is_newer;
use super::validate::{validation_state, ValidationBlock};
use crate::models::{
    ActivityCompartment, ActivityLink, ActivityLinkTarget, ActivityRow, ActivityState,
    AuditProgress,
};
use anyhow::Result;
use rusqlite::Connection;

const SOURCE: &str = "audit_validations";

inventory::submit! { crate::core::uplink::AuditsAwaitingValidation(rows) }

fn link(target: ActivityLinkTarget, id: &str) -> ActivityLink {
    ActivityLink {
        target,
        id: id.to_string(),
        run_id: None,
    }
}

/// One row per finished audit nobody validated yet.
fn rows(conn: &Connection, audits: &[AuditProgress]) -> Result<Vec<ActivityRow>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, path FROM projects
          WHERE id IN (SELECT project_id FROM audit_runs
                        WHERE status = 'Completed' AND validated_at IS NULL)",
    )?;
    let projects = stmt
        .query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut rows = Vec::new();
    for (id, name, path) in projects {
        let auditing = audits
            .iter()
            .any(|audit| audit.project_id == id && audit.phase != "done");
        if !auditing {
            rows.extend(waiting_row(conn, &id, &name, &path)?);
        }
    }
    Ok(rows)
}

/// Its questions wait in the validation discussion, then the « validate » click
/// waits on the Audit tab. Archiving the unfinished discussion sets it aside; an
/// agent answering in it has its own row.
fn waiting_row(
    conn: &Connection,
    project_id: &str,
    project_name: &str,
    project_path: &str,
) -> Result<Option<ActivityRow>> {
    let Some(run) = crate::db::audit_runs::list_recent(conn, project_id, 1)?.pop() else {
        return Ok(None);
    };
    let state = validation_state(conn, project_id, false)?;
    if state.validated_at.is_some()
        || !matches!(state.blocked, None | Some(ValidationBlock::NotFinished))
    {
        return Ok(None);
    }
    let Some(discussion_id) = state.discussion_id else {
        return Ok(None);
    };
    let answering: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_dispatch_jobs
          WHERE discussion_id = ?1 AND status IN ('Pending', 'Running'))",
        [&discussion_id],
        |row| row.get(0),
    )?;
    if answering || (state.archived && !state.finished) {
        return Ok(None);
    }
    let link = if state.finished {
        link(ActivityLinkTarget::ProjectAudit, project_id)
    } else {
        link(ActivityLinkTarget::Discussion, &discussion_id)
    };
    // The repository may say more than this database: validated elsewhere,
    // or audited again since.
    let path = crate::core::scanner::resolve_host_path(project_path);
    let validated =
        crate::core::kronn_state::read(&path).is_some_and(|state| state.validated_at.is_some());
    let superseded = crate::core::audit_run_state::working_state(&path)
        .is_some_and(|state| repo_is_newer(&state, Some(&run)));
    if validated || superseded {
        return Ok(None);
    }
    let detail = if state.finished {
        None
    } else {
        let questions: u32 = conn.query_row(
            "SELECT COUNT(*) FROM discussion_questions
              WHERE discussion_id = ?1 AND state = 'pending'",
            [&discussion_id],
            |row| row.get(0),
        )?;
        Some(questions.to_string())
    };
    Ok(Some(ActivityRow {
        id: format!("{SOURCE}:{project_id}"),
        row_type: "audit_validation".to_string(),
        compartment: ActivityCompartment::NeedsDecision,
        state: ActivityState::Paused,
        source: SOURCE.to_string(),
        title: project_name.to_string(),
        detail,
        cause: None,
        project_name: None,
        started_at: run.ended_at.unwrap_or(run.started_at),
        last_activity_at: None,
        stalled: false,
        wake_at: None,
        quota: None,
        link: Some(link),
        actions: Vec::new(),
    }))
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "bell_test.rs"]
mod tests;
