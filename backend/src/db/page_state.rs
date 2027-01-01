//! Shared state belongs to the page, independently of its revision or datasets.
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

pub enum Change<'a> {
    Save(&'a str),
    Clear,
}

/// The outer option is the page in its expected project. The inner one is its save.
pub fn load(
    conn: &Connection,
    page: &str,
    project: Option<&str>,
) -> Result<Option<Option<String>>> {
    Ok(conn
        .query_row(
            "SELECT s.value_json FROM live_pages p LEFT JOIN live_page_state s ON s.page_id = p.id
             WHERE p.id = ?1 AND p.project_id IS ?2",
            params![page, project],
            |row| row.get(0),
        )
        .optional()?)
}

/// False when the page is not in this project: checked in the transaction that writes.
pub fn change(
    conn: &Connection,
    page: &str,
    project: Option<&str>,
    change: Change<'_>,
) -> Result<bool> {
    let tx = conn.unchecked_transaction()?;
    let found = tx
        .prepare_cached("SELECT 1 FROM live_pages WHERE id = ?1 AND project_id IS ?2")?
        .exists(params![page, project])?;
    if !found {
        return Ok(false);
    }
    match change {
        Change::Save(json) => tx.execute(
            "INSERT INTO live_page_state(page_id, value_json, saved_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(page_id) DO UPDATE SET value_json = excluded.value_json,
                 saved_at = excluded.saved_at",
            params![page, json, chrono::Utc::now().to_rfc3339()],
        )?,
        Change::Clear => tx.execute("DELETE FROM live_page_state WHERE page_id = ?1", [page])?,
    };
    tx.commit()?;
    Ok(true)
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::{change, load, Change::*};
    use rusqlite::Connection;

    #[test]
    fn state_survives_reopen_but_not_page_deletion() {
        let home = tempfile::tempdir().unwrap();
        let db = home.path().join("saved.db");
        let open = || {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch("PRAGMA foreign_keys=ON").unwrap();
            conn
        };
        let conn = open();
        conn.execute_batch(
            "CREATE TABLE live_pages (id TEXT PRIMARY KEY, project_id TEXT);
             INSERT INTO live_pages VALUES ('page', 'p'), ('other', 'p');",
        )
        .unwrap();
        conn.execute_batch(include_str!("sql/361_page_state.sql"))
            .unwrap();
        let json = r#"{"tile":"🌙","v":1}"#;
        assert!(change(&conn, "page", Some("p"), Save(json)).unwrap());
        drop(conn);
        let conn = open();
        assert_eq!(load(&conn, "page", None).unwrap(), None);
        for action in [Clear, Save("0")] {
            assert!(!change(&conn, "page", None, action).unwrap());
        }
        assert_eq!(load(&conn, "other", Some("p")).unwrap(), Some(None));
        assert_eq!(
            load(&conn, "page", Some("p")).unwrap(),
            Some(Some(json.into()))
        );
        conn.execute_batch(
            "DELETE FROM live_pages WHERE id='page';
             INSERT INTO live_pages VALUES ('page', 'p');",
        )
        .unwrap();
        assert_eq!(load(&conn, "page", Some("p")).unwrap(), Some(None));
    }

    #[test]
    fn a_save_the_disk_refuses_leaves_the_earlier_one() {
        let home = tempfile::tempdir().unwrap();
        let conn = Connection::open(home.path().join("full.db")).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE live_pages (id TEXT PRIMARY KEY, project_id TEXT);
             INSERT INTO live_pages VALUES ('page', NULL);",
        )
        .unwrap();
        conn.execute_batch(include_str!("sql/361_page_state.sql"))
            .unwrap();
        assert!(change(&conn, "page", None, Save("1")).unwrap());
        conn.execute_batch("PRAGMA max_page_count=24").unwrap();
        let large = format!("\"{}\"", "a".repeat(1_000_000));
        assert!(change(&conn, "page", None, Save(&large)).is_err());
        assert_eq!(load(&conn, "page", None).unwrap(), Some(Some("1".into())));
        assert!(change(&conn, "page", None, Save("2")).unwrap());
    }
}
