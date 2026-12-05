//! KT-1896 — a favourite is the `pinned` field of the object on every list.
//!
//! Projects, tasks and plugin configurations used to keep their favourites in
//! id sets of the UI preferences (`kronn:collection-favorites:*`), while
//! discussions, workflows, quick items and pages already had `pinned`.
//! Migration `315_collection_favorites_pinned` gives the three tables the
//! column and imports those id sets once from the stored preferences.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::Value;

/// The UI preference key of each id set, and the table its ids name.
pub const LEGACY_FAVORITE_KEYS: [(&str, &str); 3] = [
    ("kronn:collection-favorites:projects", "projects"),
    ("kronn:collection-favorites:planning", "planning_tasks"),
    ("kronn:collection-favorites:plugins", "mcp_configs"),
];

/// What the import did: ids pinned, and ids that named nothing any more.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FavoritesImport {
    pub pinned: usize,
    pub unknown: usize,
}

/// Adds `pinned` where it is missing, then imports the stored id sets. Runs in
/// the migration's transaction: the keys leave the preferences in the same
/// commit as the pins they became, never before.
pub fn migrate(conn: &Connection) -> Result<FavoritesImport> {
    for (_, table) in LEGACY_FAVORITE_KEYS {
        ensure_pinned_column(conn, table)?;
    }
    import_stored_sets(conn)
}

fn ensure_pinned_column(conn: &Connection, table: &str) -> Result<()> {
    // `table` is one of the constants above, never caller input.
    let present: bool = conn.query_row(
        &format!("SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name = 'pinned')"),
        [],
        |row| row.get(0),
    )?;
    if !present {
        conn.execute_batch(&format!(
            "ALTER TABLE {table} ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;"
        ))?;
    }
    Ok(())
}

fn import_stored_sets(conn: &Connection) -> Result<FavoritesImport> {
    let mut report = FavoritesImport::default();
    let stored: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'ui_preferences')",
        [],
        |row| row.get(0),
    )?;
    if !stored {
        return Ok(report);
    }
    let raw: Option<String> = conn
        .query_row(
            "SELECT values_json FROM ui_preferences WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    // No row, or one nothing can read (it reads as empty everywhere else):
    // there is no favourite to carry, and the row is left as it is.
    let Some(Ok(Value::Object(mut values))) = raw.map(|raw| serde_json::from_str(&raw)) else {
        return Ok(report);
    };
    let mut found = false;
    for (key, table) in LEGACY_FAVORITE_KEYS {
        let Some(value) = values.remove(key) else {
            continue;
        };
        found = true;
        for id in stored_ids(&value) {
            // The import is not an edit: `updated_at` stays. A task may be
            // named by its reference (`KT-12`) as well as by its id.
            let sql = if table == "planning_tasks" {
                "UPDATE planning_tasks SET pinned = 1 WHERE id = ?1 OR ('KT-' || task_number) = ?1"
                    .to_string()
            } else {
                format!("UPDATE {table} SET pinned = 1 WHERE id = ?1")
            };
            if conn.execute(&sql, params![id])? > 0 {
                report.pinned += 1;
            } else {
                report.unknown += 1;
            }
        }
    }
    if found {
        conn.execute(
            "UPDATE ui_preferences SET values_json = ?1, updated_at = datetime('now') WHERE id = 1",
            params![serde_json::to_string(&values)?],
        )?;
    }
    Ok(report)
}

/// The ids of one set: the frontend stored a JSON array of strings, itself kept
/// as a string value. Anything else holds no id.
fn stored_ids(value: &Value) -> Vec<String> {
    let parsed = match value {
        Value::String(text) => serde_json::from_str(text).unwrap_or(Value::Null),
        other => other.clone(),
    };
    let Value::Array(items) = parsed else {
        return Vec::new();
    };
    let mut ids: Vec<String> = Vec::new();
    for id in items.iter().filter_map(Value::as_str).map(str::trim) {
        if !id.is_empty() && !ids.iter().any(|known| known == id) {
            ids.push(id.to_string());
        }
    }
    ids
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::db::migrations;
    use rusqlite::params;

    const BEFORE: &str = "313_task_board_tasks_join_their_project";
    const NOW: &str = "2026-11-01T09:00:00+00:00";

    /// A database as 0.15.4 left it: no `pinned` on the three tables.
    fn previous_release() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        migrations::run_through(&conn, BEFORE).unwrap();
        for (id, name) in [("p1", "Alpha"), ("p2", "Beta")] {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![id, name, format!("/fixture/{id}"), NOW],
            )
            .unwrap();
        }
        for (number, id) in [(7, "t1"), (8, "t2"), (9, "t3")] {
            conn.execute(
                "INSERT INTO planning_tasks (id, task_number, title, created_at, updated_at)
                 VALUES (?1, ?2, 'A task', ?3, ?3)",
                params![id, number, NOW],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO mcp_servers (id, name, transport) VALUES ('srv', 'Server', 'stdio')",
            [],
        )
        .unwrap();
        for id in ["c1", "c2"] {
            conn.execute(
                "INSERT INTO mcp_configs (id, server_id, label) VALUES (?1, 'srv', ?1)",
                params![id],
            )
            .unwrap();
        }
        conn
    }

    fn store_preferences(conn: &Connection, values_json: &str) {
        conn.execute(
            "INSERT INTO ui_preferences (id, values_json) VALUES (1, ?1)",
            params![values_json],
        )
        .unwrap();
    }

    fn preferences(conn: &Connection) -> String {
        conn.query_row(
            "SELECT values_json FROM ui_preferences WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn pinned(conn: &Connection, table: &str) -> Vec<String> {
        conn.prepare(&format!(
            "SELECT id FROM {table} WHERE pinned = 1 ORDER BY id"
        ))
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
    }

    /// The frontend stored each set as a JSON string holding an array.
    fn id_set(ids: &[&str]) -> String {
        serde_json::to_string(ids).unwrap()
    }

    #[test]
    fn the_stored_id_sets_become_pins_and_leave_the_preferences() {
        let conn = previous_release();
        let values = serde_json::json!({
            "kronn:theme": "light",
            "kronn:collection-favorites:projects": id_set(&["p2"]),
            "kronn:collection-favorites:planning": id_set(&["t1", "KT-9"]),
            "kronn:collection-favorites:plugins": id_set(&["c1"]),
            "kronn:collection-view:projects": "{\"sort\":\"name\"}",
        });
        store_preferences(&conn, &values.to_string());

        migrations::run(&conn).unwrap();

        assert_eq!(pinned(&conn, "projects"), ["p2"]);
        assert_eq!(pinned(&conn, "planning_tasks"), ["t1", "t3"]);
        assert_eq!(pinned(&conn, "mcp_configs"), ["c1"]);
        let kept: serde_json::Value = serde_json::from_str(&preferences(&conn)).unwrap();
        assert_eq!(
            kept,
            serde_json::json!({
                "kronn:theme": "light",
                "kronn:collection-view:projects": "{\"sort\":\"name\"}",
            })
        );
    }

    #[test]
    fn the_import_does_not_count_as_an_edit() {
        let conn = previous_release();
        store_preferences(
            &conn,
            &serde_json::json!({ "kronn:collection-favorites:projects": id_set(&["p1"]) })
                .to_string(),
        );
        migrations::run(&conn).unwrap();
        let updated_at: String = conn
            .query_row(
                "SELECT updated_at FROM projects WHERE id = 'p1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(updated_at, NOW);
    }

    #[test]
    fn ids_that_name_nothing_are_dropped_without_failing_the_upgrade() {
        let conn = previous_release();
        store_preferences(
            &conn,
            &serde_json::json!({
                "kronn:collection-favorites:projects": id_set(&["gone", "p1", ""]),
                "kronn:collection-favorites:plugins": id_set(&["deleted-config"]),
            })
            .to_string(),
        );
        let report = migrate(&conn).unwrap();
        assert_eq!(
            report,
            FavoritesImport {
                pinned: 1,
                unknown: 2
            }
        );
        assert_eq!(pinned(&conn, "projects"), ["p1"]);
        assert!(pinned(&conn, "mcp_configs").is_empty());
        assert_eq!(preferences(&conn), "{}");
    }

    #[test]
    fn a_malformed_set_holds_no_favourite_and_is_dropped() {
        let conn = previous_release();
        store_preferences(
            &conn,
            &serde_json::json!({
                "kronn:theme": "dark",
                "kronn:collection-favorites:projects": "[not json",
                "kronn:collection-favorites:planning": "{\"t1\":true}",
                "kronn:collection-favorites:plugins": id_set(&["c2"]),
            })
            .to_string(),
        );
        migrations::run(&conn).unwrap();
        assert!(pinned(&conn, "projects").is_empty());
        assert!(pinned(&conn, "planning_tasks").is_empty());
        assert_eq!(pinned(&conn, "mcp_configs"), ["c2"]);
        assert_eq!(preferences(&conn), r#"{"kronn:theme":"dark"}"#);
    }

    #[test]
    fn an_unreadable_preference_row_is_left_as_it_is() {
        let conn = previous_release();
        store_preferences(&conn, "not json");
        migrations::run(&conn).unwrap();
        assert_eq!(preferences(&conn), "not json");
        assert!(pinned(&conn, "projects").is_empty());
    }

    #[test]
    fn a_database_with_no_preferences_gets_the_columns() {
        let conn = previous_release();
        migrations::run(&conn).unwrap();
        for (_, table) in LEGACY_FAVORITE_KEYS {
            assert!(pinned(&conn, table).is_empty(), "{table}");
        }
        let rows: i64 = conn
            .query_row("SELECT COUNT(*) FROM ui_preferences", [], |row| row.get(0))
            .unwrap();
        assert_eq!(rows, 0, "no preference row is invented");
    }

    #[test]
    fn a_second_start_changes_nothing() {
        let conn = previous_release();
        store_preferences(
            &conn,
            &serde_json::json!({ "kronn:collection-favorites:projects": id_set(&["p1"]) })
                .to_string(),
        );
        migrations::run(&conn).unwrap();
        // The user unpins it afterwards: running again must not bring it back.
        conn.execute("UPDATE projects SET pinned = 0 WHERE id = 'p1'", [])
            .unwrap();
        migrations::run(&conn).unwrap();
        assert_eq!(migrate(&conn).unwrap(), FavoritesImport::default());
        assert!(pinned(&conn, "projects").is_empty());
    }
}
