//! Persistence for reusable shell-free CLI collectors.

use anyhow::Result;
use rusqlite::{params, Connection};

use super::parse_dt;
use crate::models::{CollectQuickExecOutputFormat, QuickExec};

const COLUMNS: &str = "id, name, description, icon, project_id, command, args_json, \
    timeout_secs, output_format, variables_json, created_at, updated_at, pinned, \
    unmodelled_args_approved, agent_written, approved_by_trust";

fn parse_output_format(value: &str) -> CollectQuickExecOutputFormat {
    match value {
        "text" => CollectQuickExecOutputFormat::Text,
        "lines" => CollectQuickExecOutputFormat::Lines,
        "csv" => CollectQuickExecOutputFormat::Csv,
        _ => CollectQuickExecOutputFormat::Json,
    }
}

fn output_format_name(value: CollectQuickExecOutputFormat) -> &'static str {
    match value {
        CollectQuickExecOutputFormat::Json => "json",
        CollectQuickExecOutputFormat::Text => "text",
        CollectQuickExecOutputFormat::Lines => "lines",
        CollectQuickExecOutputFormat::Csv => "csv",
    }
}

fn row_to_quick_exec(row: &rusqlite::Row<'_>) -> rusqlite::Result<QuickExec> {
    let args_json: String = row.get(6)?;
    let variables_json: String = row.get(9)?;
    let output_format: String = row.get(8)?;
    Ok(QuickExec {
        id: row.get(0)?,
        name: row.get(1)?,
        description: row.get(2)?,
        icon: row.get(3)?,
        project_id: row.get(4)?,
        command: row.get(5)?,
        args: serde_json::from_str(&args_json).unwrap_or_default(),
        timeout_secs: row.get::<_, i64>(7)?.clamp(1, 1800) as u32,
        output_format: parse_output_format(&output_format),
        variables: serde_json::from_str(&variables_json).unwrap_or_default(),
        pinned: row.get::<_, i32>(12).unwrap_or(0) != 0,
        unmodelled_args_approved: (row.get::<_, i32>(13).unwrap_or(0) == 1).then_some(true),
        agent_written: (row.get::<_, i32>(14).unwrap_or(0) != 0).then_some(true),
        approved_by_trust: (row.get::<_, i32>(15).unwrap_or(0) != 0).then_some(true),
        created_at: parse_dt(row.get(10)?),
        updated_at: parse_dt(row.get(11)?),
    })
}

pub fn list_quick_execs(conn: &Connection) -> Result<Vec<QuickExec>> {
    let sql = format!("SELECT {COLUMNS} FROM quick_execs ORDER BY updated_at DESC");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], row_to_quick_exec)?;
    Ok(rows.filter_map(|row| row.ok()).collect())
}

/// `list_quick_execs` for one project, in the same order: the rows of the
/// other projects are neither read nor parsed.
pub fn list_quick_execs_for_project(conn: &Connection, project_id: &str) -> Result<Vec<QuickExec>> {
    let sql =
        format!("SELECT {COLUMNS} FROM quick_execs WHERE project_id = ?1 ORDER BY updated_at DESC");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![project_id], row_to_quick_exec)?;
    Ok(rows.filter_map(|row| row.ok()).collect())
}

pub fn get_quick_exec(conn: &Connection, id: &str) -> Result<Option<QuickExec>> {
    let sql = format!("SELECT {COLUMNS} FROM quick_execs WHERE id = ?1");
    Ok(conn.query_row(&sql, [id], row_to_quick_exec).ok())
}

pub fn insert_quick_exec(conn: &Connection, quick_exec: &QuickExec) -> Result<()> {
    conn.execute(
        "INSERT INTO quick_execs (
            id, name, description, icon, project_id, command, args_json,
            timeout_secs, output_format, variables_json, created_at, updated_at,
            unmodelled_args_approved, agent_written, approved_by_trust
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            quick_exec.id,
            quick_exec.name,
            quick_exec.description,
            quick_exec.icon,
            quick_exec.project_id,
            quick_exec.command,
            serde_json::to_string(&quick_exec.args)?,
            i64::from(quick_exec.timeout_secs),
            output_format_name(quick_exec.output_format),
            serde_json::to_string(&quick_exec.variables)?,
            quick_exec.created_at.to_rfc3339(),
            quick_exec.updated_at.to_rfc3339(),
            i32::from(quick_exec.unmodelled_args_approved == Some(true)),
            i32::from(quick_exec.agent_written == Some(true)),
            i32::from(quick_exec.approved_by_trust == Some(true)),
        ],
    )?;
    Ok(())
}

pub fn update_quick_exec(conn: &Connection, quick_exec: &QuickExec) -> Result<()> {
    conn.execute(
        "UPDATE quick_execs SET
            name = ?2, description = ?3, icon = ?4, project_id = ?5,
            command = ?6, args_json = ?7, timeout_secs = ?8,
            output_format = ?9, variables_json = ?10, updated_at = ?11,
            unmodelled_args_approved = ?12, agent_written = ?13, approved_by_trust = ?14
         WHERE id = ?1",
        params![
            quick_exec.id,
            quick_exec.name,
            quick_exec.description,
            quick_exec.icon,
            quick_exec.project_id,
            quick_exec.command,
            serde_json::to_string(&quick_exec.args)?,
            i64::from(quick_exec.timeout_secs),
            output_format_name(quick_exec.output_format),
            serde_json::to_string(&quick_exec.variables)?,
            quick_exec.updated_at.to_rfc3339(),
            i32::from(quick_exec.unmodelled_args_approved == Some(true)),
            i32::from(quick_exec.agent_written == Some(true)),
            i32::from(quick_exec.approved_by_trust == Some(true)),
        ],
    )?;
    Ok(())
}

pub fn update_quick_exec_pinned(conn: &Connection, id: &str, pinned: bool) -> Result<bool> {
    Ok(conn.execute(
        "UPDATE quick_execs SET pinned = ?2 WHERE id = ?1",
        params![id, pinned as i32],
    )? > 0)
}

/// A human's « Refuser » on the line an agent saved (KT-1490): kept with the
/// line it was given for, so a line edited since is asked again.
pub fn record_activation_refusal(
    conn: &Connection,
    id: &str,
    command: &str,
    args: &[String],
) -> Result<()> {
    conn.execute(
        "INSERT INTO quick_exec_activation_refusals (quick_exec_id, command, args_json, refused_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(quick_exec_id) DO UPDATE SET
            command = excluded.command, args_json = excluded.args_json,
            refused_at = excluded.refused_at",
        params![
            id,
            command,
            serde_json::to_string(args)?,
            chrono::Utc::now().to_rfc3339()
        ],
    )?;
    Ok(())
}

/// What a human's decision on a waiting line came to (KT-1490).
#[derive(Debug)]
pub enum WaitingLineOutcome {
    /// The Quick Exec no longer exists.
    Gone,
    /// The check refused the stored line, or the line changed under the write.
    Refused(String),
    /// The decision is recorded; the Quick Exec as it now stands.
    Settled(Box<QuickExec>),
}

/// A human activates, or refuses, the line they read: the read, the check and
/// the write are one immediate transaction, and the write is conditional on the
/// exact line the check saw, so an edit (or a delete) cannot slip between them.
/// An activation sets the approval and clears the trust-level mark (the approval
/// is now a human's, which lowering a level must not take back) and nothing
/// else — it never rewrites a field an agent changed since, and a row that
/// moved reports a conflict rather than a success.
pub fn settle_waiting_line(
    conn: &Connection,
    id: &str,
    activate: bool,
    check: impl FnOnce(&QuickExec) -> Result<(), String>,
) -> Result<WaitingLineOutcome> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let Some(mut item) = get_quick_exec(&tx, id)? else {
        return Ok(WaitingLineOutcome::Gone);
    };
    // The stored text of the line, read with the line the check sees.
    let args_json: String = tx.query_row(
        "SELECT args_json FROM quick_execs WHERE id = ?1",
        [id],
        |row| row.get(0),
    )?;
    if let Err(why) = check(&item) {
        return Ok(WaitingLineOutcome::Refused(why));
    }
    let changed = || {
        WaitingLineOutcome::Refused(
            "La ligne de cette Quick Exec a changé depuis que vous l'avez lue : relisez-la avant de décider."
                .into(),
        )
    };
    if activate {
        let updated_at = chrono::Utc::now();
        let rows = tx.execute(
            "UPDATE quick_execs SET unmodelled_args_approved = 1, approved_by_trust = 0,
                    updated_at = ?2
             WHERE id = ?1 AND command = ?3 AND args_json = ?4 AND agent_written = ?5",
            params![
                id,
                updated_at.to_rfc3339(),
                item.command,
                args_json,
                i32::from(item.agent_written == Some(true)),
            ],
        )?;
        if rows != 1 {
            return Ok(changed());
        }
        clear_activation_refusal(&tx, id)?;
        item.unmodelled_args_approved = Some(true);
        // A human approval replaces a level's: a later revoke leaves it alone.
        item.approved_by_trust = None;
        item.updated_at = updated_at;
    } else {
        record_activation_refusal(&tx, id, &item.command, &item.args)?;
    }
    tx.commit()?;
    Ok(WaitingLineOutcome::Settled(Box::new(item)))
}

pub fn clear_activation_refusal(conn: &Connection, id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM quick_exec_activation_refusals WHERE quick_exec_id = ?1",
        [id],
    )?;
    Ok(())
}

/// The Quick Execs whose current line a human refused to activate.
pub fn refused_activation_ids(conn: &Connection) -> Result<std::collections::HashSet<String>> {
    let mut stmt = conn.prepare(
        "SELECT r.quick_exec_id FROM quick_exec_activation_refusals r
         JOIN quick_execs q ON q.id = r.quick_exec_id
         WHERE q.command = r.command AND q.args_json = r.args_json",
    )?;
    let ids = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .filter_map(|row| row.ok())
        .collect();
    Ok(ids)
}

pub fn delete_quick_exec(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM quick_execs WHERE id = ?1", [id])?;
    Ok(())
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn roundtrip_preserves_csv_and_literal_argv() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let item = QuickExec {
            approved_by_trust: None,
            id: "qe-1".into(),
            pinned: false,
            name: "AWS inventory".into(),
            icon: "⌘".into(),
            description: "Collect instances".into(),
            project_id: None,
            command: "aws".into(),
            args: vec![
                "ec2".into(),
                "describe-instances".into(),
                "{{region}}".into(),
            ],
            timeout_secs: 90,
            output_format: CollectQuickExecOutputFormat::Csv,
            variables: vec![],
            created_at: Utc::now(),
            updated_at: Utc::now(),
            unmodelled_args_approved: None,
            agent_written: None,
        };
        insert_quick_exec(&conn, &item).unwrap();
        let loaded = get_quick_exec(&conn, "qe-1").unwrap().unwrap();
        assert_eq!(loaded.args, item.args);
        assert_eq!(loaded.output_format, CollectQuickExecOutputFormat::Csv);
        assert_eq!(list_quick_execs(&conn).unwrap().len(), 1);
        delete_quick_exec(&conn, "qe-1").unwrap();
        assert!(get_quick_exec(&conn, "qe-1").unwrap().is_none());
    }
}
