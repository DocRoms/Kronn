//! Resolve the same task references during proposal ingestion and planning writes.
use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OptionalExtension};

pub(crate) fn ensure_task_exists(conn: &Connection, task_id: &str) -> Result<()> {
    let exists: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM planning_tasks WHERE id = ?1)",
        [task_id],
        |row| row.get(0),
    )?;
    if !exists {
        bail!("Planning task not found");
    }
    Ok(())
}

pub(crate) fn resolve_task_id(conn: &Connection, reference: &str) -> Result<String> {
    if let Some(number) = reference
        .strip_prefix("KT-")
        .or_else(|| reference.strip_prefix("kt-"))
        .and_then(|value| value.parse::<i64>().ok())
    {
        return conn
            .query_row(
                "SELECT id FROM planning_tasks WHERE task_number = ?1",
                [number],
                |row| row.get(0),
            )
            .optional()?
            .context("Planning task not found");
    }
    // KT-2695 — the address of its ticket names a task too, when only one has it.
    if reference.starts_with("https://") {
        let mut statement = conn.prepare(
            "SELECT DISTINCT task_id FROM planning_task_links WHERE rtrim(url, '/') = rtrim(?1, '/') LIMIT 2",
        )?;
        let tasks = statement
            .query_map([reference], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        return match tasks.as_slice() {
            [task] => Ok(task.clone()),
            [] => anyhow::bail!("Planning task not found"),
            _ => anyhow::bail!(
                "Several tasks link this address: it must name one, use its KT reference"
            ),
        };
    }
    ensure_task_exists(conn, reference)?;
    Ok(reference.to_string())
}

/// The task id a reference (`KT-12` or an id) names, as every planning
/// handler resolves it; `None` when it names no task.
pub fn lookup_task_id(conn: &Connection, reference: &str) -> Result<Option<String>> {
    match resolve_task_id(conn, reference) {
        Ok(id) => Ok(Some(id)),
        Err(error) if error.to_string().contains("not found") => Ok(None),
        Err(error) => Err(error),
    }
}
