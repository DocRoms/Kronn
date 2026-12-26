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
/// execution it was given for (KT-2212: the digest of the line and of what
/// feeds or frames it, `api::quick_execs::execution_digest`), so a Quick Exec
/// whose line or variables changed since is asked again. The digest is stored
/// in the legacy `args_json` column; a refusal recorded before KT-2212 (an
/// argv array) matches no digest, and its card asks again. The row stays until
/// a human activates the line ([`clear_activation_refusal`]): until then a
/// level never approves the line, whatever it runs ([`level_refused`]).
///
/// KT-2212 (owner decision, 5 December 2026): the refusal also blocks the
/// line's binary in its project ([`record_binary_block`]).
pub(crate) fn record_activation_refusal(
    conn: &Connection,
    item: &QuickExec,
    execution: &str,
) -> Result<()> {
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO quick_exec_activation_refusals (quick_exec_id, command, args_json, refused_at)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(quick_exec_id) DO UPDATE SET
            command = excluded.command, args_json = excluded.args_json,
            refused_at = excluded.refused_at",
        params![item.id, item.command, execution, now],
    )?;
    record_binary_block(conn, item)?;
    // The refused line loses a level's approval too (round 8): refused while
    // it waited because no sandbox was active, it would otherwise run again on
    // that approval once the sandbox is back. A human's approval is kept.
    crate::db::trust::withdraw_object(
        conn,
        &crate::db::trust::TrustObject::quick_exec(&item.id),
        "a human refused this Quick Exec line",
        crate::models::TrustWithdrawal::LineRefused,
    )?;
    Ok(())
}

/// The binary a Quick Exec command runs, as a block names it (KT-2212): the
/// command trimmed, ASCII-lowercased, without a trailing `.exe`, `.cmd`,
/// `.bat` or `.com`. `Curl`, `CURL.exe` and `curl` are one binary. A command
/// is one bare name (no path: `api::quick_execs::validate_request`), so no
/// directory is stripped; a link on PATH (`python3` -> `python3.12`) is not
/// resolved: the two names are two binaries.
pub fn binary_of(command: &str) -> String {
    crate::models::program_binary(command)
}

/// Whether `name` is a plain program name (KT-2212, round 8): ASCII letters,
/// digits and `._+-` only, as a validation executable. A case-insensitive
/// disk folds some non-ASCII letters to ASCII ones (APFS: `ſ` to `s`, the
/// Kelvin sign to `k`), so `awſ` would run `aws` while naming another binary;
/// a command is refused at save unless plain.
pub fn plain_program_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '-'))
}

/// The commands of a workflow step that a level's `ExecStepLine` grant covers
/// (KT-2212, round 10): its Exec command, its setup command and the command of
/// each inline CollectApiData source. A wrapper or launcher is never a command
/// (owner decision, 5 December 2026), so each is the program that runs.
pub fn step_commands(step: &crate::models::WorkflowStep) -> Vec<String> {
    let mut commands: Vec<String> = [
        step.exec_command.as_deref(),
        step.exec_setup_command.as_deref(),
    ]
    .into_iter()
    .flatten()
    .map(str::to_owned)
    .collect();
    if let Some(config) = &step.collect_api_data {
        commands.extend(
            config
                .sources
                .iter()
                .filter_map(|source| source.quick_exec.as_ref())
                .map(|exec| exec.command.clone()),
        );
    }
    commands.retain(|command| !command.trim().is_empty());
    commands
}

/// The block that holds one of `step`'s commands ([`step_commands`]) in
/// `project_id`, if a human set one.
pub fn step_block(
    conn: &Connection,
    project_id: Option<&str>,
    step: &crate::models::WorkflowStep,
) -> Result<Option<crate::models::QuickExecBinaryBlock>> {
    for command in step_commands(step) {
        if let Some(block) = binary_block(conn, project_id, &command)? {
            return Ok(Some(block));
        }
    }
    Ok(None)
}

/// A human refused `item`: its binary is blocked in its project. A global
/// line blocks nothing (a level never approves a global line anyway). A later
/// refusal of the same binary renews the block with this line and date.
pub(crate) fn record_binary_block(conn: &Connection, item: &QuickExec) -> Result<()> {
    let Some(project) = item.project_id.as_deref().filter(|id| !id.is_empty()) else {
        return Ok(());
    };
    // The command's binary: a wrapper is never a command (round 10), so the
    // command is the program the line runs.
    let binary = binary_of(&item.command);
    conn.execute(
        "INSERT INTO quick_exec_binary_blocks
            (project_id, binary, quick_exec_id, quick_exec_name, refused_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(project_id, binary) DO UPDATE SET
            quick_exec_id = excluded.quick_exec_id,
            quick_exec_name = excluded.quick_exec_name,
            refused_at = excluded.refused_at",
        params![
            project,
            binary,
            item.id,
            item.name,
            chrono::Utc::now().to_rfc3339()
        ],
    )?;
    // What a level approved before the block, in this project and running
    // this binary, is taken back (round 8), as lowering the level would: the
    // human said no more of it from agents here. A line a human approved is
    // left alone (`trust::withdraw_object` keeps it). The refused line itself
    // is the refusal's to take back (`record_activation_refusal`).
    let why = format!("a human blocked `{binary}` from agents in this project");
    for line in list_quick_execs(conn)? {
        if line.id != item.id
            && line.approved_by_trust == Some(true)
            && line.project_id.as_deref() == Some(project)
            && binary_of(&line.command) == binary
        {
            crate::db::trust::withdraw_object(
                conn,
                &crate::db::trust::TrustObject::quick_exec(&line.id),
                &why,
                crate::models::TrustWithdrawal::BinaryBlocked {
                    binary: binary.to_owned(),
                },
            )?;
        }
    }
    // The same for the workflow steps a level approved in this project whose
    // Exec, setup or inline CollectApiData source command is that binary
    // (round 10): the human said no `binary` from agents here, whatever
    // carries it. A project-less workflow's steps are never a level's.
    for workflow in crate::db::workflows::list_workflows(conn)? {
        if workflow.project_id.as_deref() != Some(project) {
            continue;
        }
        let held: Vec<String> = workflow
            .steps
            .iter()
            .chain(&workflow.on_failure)
            .filter(|step| step.exec_approved_by_trust == Some(true))
            .filter(|step| {
                step_commands(step)
                    .iter()
                    .any(|command| binary_of(command) == binary)
            })
            .map(|step| step.name.clone())
            .collect();
        for step in held {
            crate::db::trust::withdraw_object(
                conn,
                &crate::db::trust::TrustObject::workflow_step(&workflow.id, &step),
                &why,
                crate::models::TrustWithdrawal::BinaryBlocked {
                    binary: binary.to_owned(),
                },
            )?;
        }
    }
    Ok(())
}

/// The block on the binary `command` runs in `project_id`, if a human set one.
/// A wrapper is never a command (round 10), so the command's binary is the
/// program that runs.
pub fn binary_block(
    conn: &Connection,
    project_id: Option<&str>,
    command: &str,
) -> Result<Option<crate::models::QuickExecBinaryBlock>> {
    let Some(project) = project_id.filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    Ok(query_blocks(
        conn,
        "WHERE project_id = ?1 AND binary = ?2",
        params![project, binary_of(command)],
    )?
    .pop())
}

/// Every block, or a project's only.
pub fn list_binary_blocks(
    conn: &Connection,
    project_id: Option<&str>,
) -> Result<Vec<crate::models::QuickExecBinaryBlock>> {
    match project_id.filter(|id| !id.is_empty()) {
        Some(project) => query_blocks(conn, "WHERE project_id = ?1", params![project]),
        None => query_blocks(conn, "", params![]),
    }
}

fn query_blocks(
    conn: &Connection,
    filter: &str,
    values: &[&dyn rusqlite::ToSql],
) -> Result<Vec<crate::models::QuickExecBinaryBlock>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT project_id, binary, quick_exec_id, quick_exec_name, refused_at
         FROM quick_exec_binary_blocks {filter} ORDER BY project_id, binary"
    ))?;
    let rows = stmt.query_map(values, |row| {
        Ok(crate::models::QuickExecBinaryBlock {
            project_id: row.get(0)?,
            binary: row.get(1)?,
            quick_exec_id: row.get(2)?,
            quick_exec_name: row.get(3)?,
            refused_at: parse_dt(row.get(4)?),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// A human lifts the block on `binary` in `project_id` (KT-2212): the level
/// approves that binary again there. `false`: there was no such block.
pub fn lift_binary_block(conn: &Connection, project_id: &str, binary: &str) -> Result<bool> {
    Ok(conn.execute(
        "DELETE FROM quick_exec_binary_blocks WHERE project_id = ?1 AND binary = ?2",
        params![project_id, binary_of(binary)],
    )? > 0)
}

/// Whether a trust level must leave a line to a human because a human refused
/// it (KT-2212): the line (`id`) has a refusal no human activation lifted
/// since, whatever it runs now, or a human refused an agent's line running
/// `command`'s binary in the line's project and no human lifted that block.
/// The one check of every place a level approves a Quick Exec line.
pub fn level_refused(
    conn: &Connection,
    id: Option<&str>,
    project_id: Option<&str>,
    command: &str,
) -> Result<bool> {
    if let Some(id) = id {
        let line_refused: bool = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM quick_exec_activation_refusals WHERE quick_exec_id = ?1)",
            [id],
            |row| row.get(0),
        )?;
        if line_refused {
            return Ok(true);
        }
    }
    Ok(binary_block(conn, project_id, command)?.is_some())
}

/// At run time (KT-2212, round 8): an agent's line only a level approved does
/// not run while a human's block holds its binary in its project, even if its
/// grant won a race with the block. A line a human approved runs.
pub fn refuse_blocked_level_line(conn: &Connection, item: &QuickExec) -> anyhow::Result<()> {
    if item.approved_by_trust != Some(true) {
        return Ok(());
    }
    if let Some(block) = binary_block(conn, item.project_id.as_deref(), &item.command)? {
        anyhow::bail!(
            "Action rapide CLI « {} » refusée : un humain a bloqué `{}` venant des agents dans ce projet \
             (refus de « {} »). Le niveau de confiance ne l'approuve plus ; un humain doit \
             l'activer ou lever le blocage.",
            item.name,
            block.binary,
            block.quick_exec_name
        );
    }
    Ok(())
}

/// Why an activation or refusal could not be recorded. Keep the reason typed
/// across the transaction so the interface never has to parse a diagnostic.
#[derive(Debug)]
pub enum WaitingLineIssue {
    Stale(String),
    Changed,
    NotWaiting,
    NotRead,
}

/// What a human's decision on a waiting line came to (KT-1490).
#[derive(Debug)]
pub enum WaitingLineOutcome {
    /// The Quick Exec no longer exists.
    Gone,
    /// The check refused the stored line, or the line changed under the write.
    Refused(WaitingLineIssue),
    /// The decision is recorded; the Quick Exec as it now stands.
    Settled(Box<QuickExec>),
}

/// A human activates, or refuses, the line they read: the read, the check and
/// the write are one immediate transaction, and the write is conditional on the
/// exact execution the check saw (the line, its variables, timeout, output and
/// project: KT-2212), so an edit (or a delete) cannot slip between them.
/// An activation sets the approval and clears the trust-level mark (the approval
/// is now a human's, which lowering a level must not take back) and nothing
/// else — it never rewrites a field an agent changed since, and a row that
/// moved reports a conflict rather than a success. `digest` gives the stored
/// line's execution digest, which a refusal is recorded with; a refusal also
/// blocks the line's binary in its project ([`record_binary_block`]), and an
/// activation lifts the line's own refusal only, never a block.
pub fn settle_waiting_line(
    conn: &Connection,
    id: &str,
    activate: bool,
    digest: impl Fn(&QuickExec) -> String,
    check: impl Fn(&QuickExec) -> Result<(), WaitingLineIssue>,
) -> Result<WaitingLineOutcome> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let outcome = settle_in(&tx, id, activate, &digest, &check)?;
    if matches!(outcome, WaitingLineOutcome::Settled(_)) {
        tx.commit()?;
    }
    Ok(outcome)
}

/// A human activates several lines they read at once (KT-2212, round 6): one
/// immediate transaction, each line checked and written as
/// [`settle_waiting_line`] does, and all of them or none. The first line that
/// is gone, refused or changed since it was read rolls the whole list back, and
/// is returned with its id.
pub fn activate_waiting_lines(
    conn: &Connection,
    ids: &[String],
    digest: impl Fn(&QuickExec) -> String,
    check: impl Fn(&QuickExec) -> Result<(), WaitingLineIssue>,
) -> Result<Result<Vec<QuickExec>, (String, WaitingLineOutcome)>> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let mut settled = Vec::with_capacity(ids.len());
    for id in ids {
        match settle_in(&tx, id, true, &digest, &check)? {
            WaitingLineOutcome::Settled(item) => settled.push(*item),
            other => return Ok(Err((id.clone(), other))),
        }
    }
    tx.commit()?;
    Ok(Ok(settled))
}

/// One line's check and write, inside the caller's transaction (not committed).
fn settle_in(
    tx: &Connection,
    id: &str,
    activate: bool,
    digest: &dyn Fn(&QuickExec) -> String,
    check: &dyn Fn(&QuickExec) -> Result<(), WaitingLineIssue>,
) -> Result<WaitingLineOutcome> {
    let Some(mut item) = get_quick_exec(tx, id)? else {
        return Ok(WaitingLineOutcome::Gone);
    };
    // The stored text of the execution, read with the line the check sees.
    let stored: StoredExecution = tx.query_row(
        "SELECT args_json, variables_json, timeout_secs, output_format, project_id
         FROM quick_execs WHERE id = ?1",
        [id],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        },
    )?;
    let (args_json, variables_json, timeout_secs, output_format, project_id) = stored;
    if let Err(why) = check(&item) {
        return Ok(WaitingLineOutcome::Refused(why));
    }
    let execution = digest(&item);
    let changed = || WaitingLineOutcome::Refused(WaitingLineIssue::Changed);
    if activate {
        let updated_at = chrono::Utc::now();
        let rows = tx.execute(
            "UPDATE quick_execs SET unmodelled_args_approved = 1, approved_by_trust = 0,
                    updated_at = ?2
             WHERE id = ?1 AND command = ?3 AND args_json = ?4 AND agent_written = ?5
               AND variables_json = ?6 AND timeout_secs = ?7 AND output_format = ?8
               AND project_id IS ?9",
            params![
                id,
                updated_at.to_rfc3339(),
                item.command,
                args_json,
                i32::from(item.agent_written == Some(true)),
                variables_json,
                timeout_secs,
                output_format,
                project_id,
            ],
        )?;
        if rows != 1 {
            return Ok(changed());
        }
        // This line's own refusal is lifted; a block on its binary is not
        // (KT-2212): activating one `curl` line approves that line only.
        clear_activation_refusal(tx, id)?;
        item.unmodelled_args_approved = Some(true);
        // A human approval replaces a level's: a later revoke leaves it alone.
        item.approved_by_trust = None;
        item.updated_at = updated_at;
    } else {
        record_activation_refusal(tx, &item, &execution)?;
        // As it now stands: a level's approval taken back with the refusal.
        if let Some(stored) = get_quick_exec(tx, id)? {
            item = stored;
        }
    }
    Ok(WaitingLineOutcome::Settled(Box::new(item)))
}

/// The stored text of what a Quick Exec runs, as [`settle_waiting_line`] reads
/// it: argv, variables, timeout, output format and project.
type StoredExecution = (String, String, i64, String, Option<String>);

pub(crate) fn clear_activation_refusal(conn: &Connection, id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM quick_exec_activation_refusals WHERE quick_exec_id = ?1",
        [id],
    )?;
    Ok(())
}

/// The Quick Execs a human refused to activate, with the execution digest each
/// refusal was given for: the caller compares it with the current one.
pub fn refused_activations(conn: &Connection) -> Result<std::collections::HashMap<String, String>> {
    let mut stmt = conn.prepare(
        "SELECT r.quick_exec_id, r.args_json FROM quick_exec_activation_refusals r
         JOIN quick_execs q ON q.id = r.quick_exec_id",
    )?;
    let refused = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .filter_map(|row| row.ok())
        .collect();
    Ok(refused)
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
