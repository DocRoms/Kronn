//! KT-2089 — the version a human last had running, kept when an agent edits an
//! enabled workflow or a resource it uses, so the review can show what changed.
use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{Map, Value};

/// The most a kept version weighs; its largest fields are left out past it.
const MAX_BEFORE_BYTES: usize = 256 * 1024;

/// The kind of a workflow's own definition, beside the `ref:` kinds.
pub const WORKFLOW: &str = "workflow";

/// One resource as it was before its first agent edit.
#[derive(Debug, Clone, PartialEq)]
pub struct EditBefore {
    pub kind: String,
    pub target_id: String,
    pub before: Map<String, Value>,
    /// Fields too large to keep.
    pub omitted: Vec<String>,
    pub edited_by: String,
    pub edited_at: String,
}

fn bounded(before: &Value) -> (Map<String, Value>, Vec<String>) {
    let mut fields = before.as_object().cloned().unwrap_or_default();
    let mut sizes: Vec<(usize, String)> = fields
        .iter()
        .map(|(key, value)| (value.to_string().len(), key.clone()))
        .collect();
    sizes.sort();
    let mut total: usize = sizes.iter().map(|(size, _)| size).sum();
    let mut omitted = Vec::new();
    while total > MAX_BEFORE_BYTES {
        let Some((size, key)) = sizes.pop() else {
            break;
        };
        total -= size;
        fields.remove(&key);
        omitted.push(key);
    }
    (fields, omitted)
}

/// Keeps `before` for each workflow that has no earlier version of this
/// resource: what a human last approved stays, whatever is edited after.
pub fn remember(
    conn: &Connection,
    workflow_ids: &[String],
    kind: &str,
    target_id: &str,
    before: &Value,
    by: &str,
) -> Result<()> {
    if workflow_ids.is_empty() {
        return Ok(());
    }
    let (fields, omitted) = bounded(before);
    let fields = Value::Object(fields).to_string();
    let omitted = serde_json::to_string(&omitted)?;
    for workflow_id in workflow_ids {
        conn.execute(
            "INSERT OR IGNORE INTO workflow_edits_before
                (workflow_id, kind, target_id, before_json, omitted_json, edited_by, edited_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                workflow_id,
                kind,
                target_id,
                fields,
                omitted,
                by,
                chrono::Utc::now().to_rfc3339()
            ],
        )?;
    }
    Ok(())
}

pub fn forget(conn: &Connection, workflow_id: &str) -> Result<()> {
    conn.execute(
        "DELETE FROM workflow_edits_before WHERE workflow_id = ?1",
        [workflow_id],
    )?;
    Ok(())
}

/// Whether there is a version to compare the workflow with.
pub fn kept(conn: &Connection, workflow_id: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_edits_before WHERE workflow_id = ?1)",
        [workflow_id],
        |row| row.get(0),
    )?)
}

/// The workflow's own definition first, then the resources in edit order.
pub fn list(conn: &Connection, workflow_id: &str) -> Result<Vec<EditBefore>> {
    let mut stmt = conn.prepare(
        "SELECT kind, target_id, before_json, omitted_json, edited_by, edited_at
           FROM workflow_edits_before
          WHERE workflow_id = ?1
          ORDER BY kind != 'workflow' OR target_id != ?1, edited_at, kind, target_id",
    )?;
    let rows = stmt.query_map([workflow_id], |row| {
        Ok((
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            EditBefore {
                kind: row.get(0)?,
                target_id: row.get(1)?,
                before: Map::new(),
                omitted: Vec::new(),
                edited_by: row.get(4)?,
                edited_at: row.get(5)?,
            },
        ))
    })?;
    let mut kept = Vec::new();
    for row in rows {
        let (before, omitted, mut edit) = row?;
        edit.before = serde_json::from_str(&before)?;
        edit.omitted = serde_json::from_str(&omitted)?;
        kept.push(edit);
    }
    Ok(kept)
}

/// Whether Kronn turned the workflow off on its own while a human's version
/// was running: only then is there an approved version to compare with.
pub fn off_since_a_human_version(conn: &Connection, workflow_id: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflows WHERE id = ?1 AND enabled = 0 AND disabled_reason
            IN ('agent_edit', 'dependency_edited_by_agent', 'repeated_failure'))",
        [workflow_id],
        |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
        crate::db::migrations::run(&conn).unwrap();
        conn.execute(
            "INSERT INTO workflows (id, name, trigger_json, steps_json, enabled, created_at, updated_at)
             VALUES ('w', 'W', '{\"type\":\"Manual\"}', '[]', 0, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn
    }

    #[test]
    fn the_first_version_stays_whatever_is_edited_after() {
        let conn = conn();
        let ids = ["w".to_string()];
        for text in ["human", "agent"] {
            let before = serde_json::json!({ "prompt_template": text });
            remember(&conn, &ids, "prompt", "qp", &before, "Codex").unwrap();
        }
        let kept = list(&conn, "w").unwrap();
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].before["prompt_template"], "human");
        forget(&conn, "w").unwrap();
        assert!(list(&conn, "w").unwrap().is_empty());
    }

    #[test]
    fn a_kept_version_is_bounded_and_names_what_it_leaves_out() {
        let conn = conn();
        let before = serde_json::json!({
            "content": "x".repeat(MAX_BEFORE_BYTES), "name": "Skill"
        });
        remember(&conn, &["w".into()], "skill", "s", &before, "Codex").unwrap();
        let kept = list(&conn, "w").unwrap().remove(0);
        assert_eq!(kept.omitted, ["content"]);
        assert_eq!(kept.before["name"], "Skill");
    }

    #[test]
    fn a_deleted_workflow_takes_its_kept_versions() {
        let conn = conn();
        remember(
            &conn,
            &["w".into()],
            WORKFLOW,
            "w",
            &serde_json::json!({}),
            "x",
        )
        .unwrap();
        conn.execute("DELETE FROM workflows WHERE id = 'w'", [])
            .unwrap();
        assert!(list(&conn, "w").unwrap().is_empty());
    }
}
