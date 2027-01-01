//! KT-2774 — « do not ask again » for what a page asks besides its buttons: fresh data and the
//! decision of a Gate. A person gives one on the card, in the transaction of what it confirms.
//! It covers what the card showed: anything else, and the card is back.
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use rusqlite::{params, Connection, OptionalExtension};

use super::live_page_action_trusts::{covers, digest, evaluate_refresh, ROW_MIN_INTERVAL_SECS};
use crate::core::project_profile::ProfileSnapshots;
use crate::models::{LivePage, LivePageApproval, LivePageApprovalKind, Workflow, WorkflowRun};
use LivePageApprovalKind::{Gate, Refresh};

/// How a run an approved refresh starts names what allowed it, for the runs it starts in turn.
pub const REFRESH_LAUNCH: &str = "refresh:";

/// What one approval is for.
#[derive(Debug, Clone, Copy)]
pub struct Key<'a> {
    pub page_id: &'a str,
    pub kind: LivePageApprovalKind,
    pub subject: &'a str,
    pub decision: &'a str,
    pub workflow_id: &'a str,
    /// The project of a Gate's run; empty for none, and for a refresh.
    pub run_project: &'a str,
}

/// What a person agrees to, with and without the repository profiles it reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Print {
    pub fingerprint: String,
    pub shown: String,
    /// The other workflows it runs, by name.
    pub also_runs: Vec<String>,
}

fn kind_text(kind: LivePageApprovalKind) -> &'static str {
    match kind {
        Refresh => "refresh",
        Gate => "gate",
    }
}

/// Writes approval `id` in the transaction of its first use, which counts as one.
pub fn remember(conn: &Connection, id: &str, key: Key<'_>, print: &Print) -> Result<()> {
    conn.execute(
        "INSERT INTO live_page_approvals
             (id, page_id, kind, subject, decision, workflow_id, fingerprint, shown, approved_at, run_project,
              used_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?9)
         ON CONFLICT (page_id, kind, subject, decision, workflow_id, run_project) DO UPDATE SET
             id = excluded.id, fingerprint = excluded.fingerprint, shown = excluded.shown,
             approved_at = excluded.approved_at, used_at = excluded.used_at",
        params![
            id,
            key.page_id,
            kind_text(key.kind),
            key.subject,
            key.decision,
            key.workflow_id,
            print.fingerprint,
            print.shown,
            Utc::now().to_rfc3339(),
            key.run_project,
        ],
    )?;
    Ok(())
}

/// The approval for `key`, when there is one: a first look, that [`hold`] checks.
pub fn find(conn: &Connection, key: Key<'_>) -> Result<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT id FROM live_page_approvals WHERE page_id = ?1 AND kind = ?2
             AND subject = ?3 AND decision = ?4 AND workflow_id = ?5 AND run_project = ?6",
            params![
                key.page_id,
                kind_text(key.kind),
                key.subject,
                key.decision,
                key.workflow_id,
                key.run_project
            ],
            |row| row.get(0),
        )
        .optional()?)
}

/// What an approval says of a request, in the transaction that acts on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    Yes,
    /// The same thing was asked a moment ago.
    TooSoon,
    No,
}

/// Whether approval `id` still covers what is about to happen, and marks it used.
pub fn hold(conn: &Connection, id: &str, print: &Print, spaced: bool) -> Result<Hold> {
    let stored: Option<(String, Option<String>)> = conn
        .query_row(
            "SELECT fingerprint, used_at FROM live_page_approvals WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((fingerprint, used)) = stored else {
        return Ok(Hold::No);
    };
    if fingerprint != print.fingerprint {
        return Ok(Hold::No);
    }
    let used = used.and_then(|used| DateTime::parse_from_rfc3339(&used).ok());
    let now = Utc::now();
    let wait = Duration::seconds(ROW_MIN_INTERVAL_SECS);
    if spaced && used.is_some_and(|used| now.signed_duration_since(used) < wait) {
        return Ok(Hold::TooSoon);
    }
    conn.execute(
        "UPDATE live_page_approvals SET used_at = ?2 WHERE id = ?1",
        params![id, now.to_rfc3339()],
    )?;
    Ok(Hold::Yes)
}

/// Withdraws one, by a person or because what it covered changed.
pub fn revoke(conn: &Connection, page_id: &str, id: &str) -> Result<bool> {
    let sql = "DELETE FROM live_page_approvals WHERE id = ?1 AND page_id = ?2";
    Ok(conn.execute(sql, [id, page_id])? > 0)
}

/// Withdraws what covers the refresh of a dataset nothing fills any more, or not one workflow.
pub fn forget_refresh(conn: &Connection, page_id: &str, dataset: &str) -> Result<()> {
    let sql = "DELETE FROM live_page_approvals
        WHERE page_id = ?1 AND kind = 'refresh' AND subject = ?2";
    conn.execute(sql, [page_id, dataset])?;
    Ok(())
}

/// Whether `workflow` is still the one that fills `dataset`, as a request would find it.
fn fills(conn: &Connection, page_id: &str, dataset: &str, workflow: &str) -> Result<bool> {
    let found = super::live_pages::datasets::producers(conn, page_id, dataset)?;
    Ok(found.is_some_and(|(_, found)| matches!(&found[..], [one] if one.id == workflow)))
}

/// What a refresh of `dataset` by `workflow` is approved as, or why it always asks.
pub fn refresh_print(
    conn: &Connection,
    page_id: &str,
    dataset: &str,
    workflow: &Workflow,
    profiles: &ProfileSnapshots,
) -> Result<std::result::Result<Print, super::live_page_action_trusts::LivePageActionTrustRefusal>>
{
    let of = |profiles| evaluate_refresh(conn, page_id, dataset, workflow, profiles);
    let (fingerprint, also_runs) = match of(profiles)? {
        Ok(found) => (found.fingerprint, found.also_runs),
        Err(refusal) => return Ok(Err(refusal)),
    };
    let shown = match of(&ProfileSnapshots::new())? {
        Ok(found) => found.fingerprint,
        Err(refusal) => return Ok(Err(refusal)),
    };
    Ok(Ok(Print {
        fingerprint,
        shown,
        also_runs,
    }))
}

/// Whether the approval behind a refresh covers a workflow its run is about to start.
pub fn covers_triggered(
    conn: &Connection,
    id: &str,
    snapshot: &Workflow,
    profiles: &ProfileSnapshots,
) -> Result<bool> {
    let sql = "SELECT page_id, subject, workflow_id, fingerprint FROM live_page_approvals
        WHERE id = ?1 AND kind = 'refresh'";
    type Row = (String, String, String, String);
    let row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Row> {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    };
    let stored = conn.query_row(sql, [id], row).optional()?;
    let Some((page_id, dataset, workflow_id, fingerprint)) = stored else {
        return Ok(false);
    };
    let Some(workflow) = crate::db::workflows::get_workflow(conn, &workflow_id)? else {
        return Ok(false);
    };
    if !fills(conn, &page_id, &dataset, &workflow_id)? {
        return Ok(false);
    }
    let sql = "SELECT project_id FROM live_pages WHERE id = ?1";
    let project: Option<String> = conn.query_row(sql, [&page_id], |row| row.get(0))?;
    Ok(
        match evaluate_refresh(conn, &page_id, &dataset, &workflow, profiles)? {
            Ok(found) => {
                found.fingerprint == fingerprint
                    && covers(conn, &found, snapshot, project.as_deref(), profiles)?
            }
            Err(_) => false,
        },
    )
}

/// What one answer to the Gate `run` waits on is approved as. `None` when it always asks: the
/// safety approval before a run is no step of its workflow, and a run whose revision is not
/// known, or is not the workflow as it stands, is not what the next one executes.
pub fn gate_print(
    conn: &Connection,
    page: &LivePage,
    run: &WorkflowRun,
    workflow: &Workflow,
    step: &str,
    decision: &str,
) -> Result<Option<Print>> {
    use crate::workflows::run_pins;
    if step == crate::workflows::safety::APPROVAL_STEP {
        return Ok(None);
    }
    let pinned = run_pins::pinned_fingerprint(conn, &run.id)?;
    let (Some(executed), Some(scope)) = (pinned, run_pins::pinned_scope_revision(conn, &run.id)?)
    else {
        return Ok(None);
    };
    if scope != gate_scope(conn, workflow, run.project_id.as_deref())? {
        return Ok(None);
    }
    let print =
        |revision: &str| gate_digest(page, &run.project_id, workflow, revision, step, decision);
    Ok(Some(Print {
        fingerprint: print(&executed)?,
        shown: print(&scope)?,
        also_runs: Vec::new(),
    }))
}

fn gate_digest(
    page: &LivePage,
    run_project: &Option<String>,
    workflow: &Workflow,
    revision: &str,
    step: &str,
    decision: &str,
) -> Result<String> {
    digest(serde_json::json!([
        page.id,
        page.project_id,
        page.current_revision_id,
        run_project,
        workflow.id,
        revision,
        step,
        decision
    ]))
}

fn gate_scope(conn: &Connection, workflow: &Workflow, project: Option<&str>) -> Result<String> {
    // A run executes its workflow as one of the project it runs for.
    let mut as_run = workflow.clone();
    as_run.project_id = project.map(str::to_owned).or(as_run.project_id);
    let project = as_run.project_id.clone();
    crate::workflows::run_pins::revision_fingerprint(conn, &as_run, project.as_deref())
}

/// The approvals of a page that still stand. One whose workflow or page changed is withdrawn
/// here: the list never shows as given what the next request would ask again.
pub fn list(conn: &Connection, page: &LivePage) -> Result<Vec<LivePageApproval>> {
    let mut read = conn.prepare(
        "SELECT a.id, a.kind, a.subject, a.decision, a.workflow_id, w.name, a.approved_at, a.shown,
                a.run_project, p.name
         FROM live_page_approvals a JOIN workflows w ON w.id = a.workflow_id
         LEFT JOIN projects p ON p.id = a.run_project
         WHERE a.page_id = ?1 ORDER BY w.name, a.subject, a.decision",
    )?;
    let rows = read.query_map([&page.id], |row| {
        let kind: String = row.get(1)?;
        let approval = LivePageApproval {
            id: row.get(0)?,
            kind: if kind == "gate" { Gate } else { Refresh },
            subject: row.get(2)?,
            decision: row.get(3)?,
            workflow_id: row.get(4)?,
            workflow_name: row.get(5)?,
            approved_at: row.get(6)?,
            project_name: row.get(9)?,
        };
        Ok((approval, row.get::<_, String>(7)?, row.get(8)?))
    })?;
    let mut standing = Vec::new();
    for row in rows.collect::<rusqlite::Result<Vec<_>>>()? {
        let (approval, shown, run_project): (_, _, String) = row;
        let run_project = Some(run_project).filter(|id| !id.is_empty());
        let Some(workflow) = crate::db::workflows::get_workflow(conn, &approval.workflow_id)?
        else {
            continue;
        };
        let now = match approval.kind {
            Refresh if !fills(conn, &page.id, &approval.subject, &workflow.id)? => None,
            Refresh => evaluate_refresh(
                conn,
                &page.id,
                &approval.subject,
                &workflow,
                &ProfileSnapshots::new(),
            )?
            .ok()
            .map(|found| found.fingerprint),
            Gate => {
                let scope = gate_scope(conn, &workflow, run_project.as_deref())?;
                let (step, decision) = (&approval.subject, &approval.decision);
                Some(gate_digest(
                    page,
                    &run_project,
                    &workflow,
                    &scope,
                    step,
                    decision,
                )?)
            }
        };
        if now == Some(shown) {
            standing.push(approval);
        } else {
            revoke(conn, &page.id, &approval.id)?;
        }
    }
    Ok(standing)
}
