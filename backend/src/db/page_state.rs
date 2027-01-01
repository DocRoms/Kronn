//! Shared state belongs to the page, independently of its revision or datasets.
use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

pub enum Change<'a> {
    Save(&'a str),
    Clear,
}

/// A save, or that there is none, and the version that names it.
#[derive(Debug, PartialEq, Eq)]
pub struct Saved {
    pub json: Option<String>,
    pub version: String,
}

/// What a write came to. The version is the one that is there from now on.
#[derive(Debug, PartialEq, Eq)]
pub enum Changed {
    Done(String),
    /// Another save than the one the page named.
    Conflict,
    /// The page is not in this project.
    NotHere,
}

/// The save of a page in its expected project.
pub fn load(conn: &Connection, page: &str, project: Option<&str>) -> Result<Option<Saved>> {
    Ok(conn
        .query_row(
            "SELECT s.value_json, coalesce(p.state_version, '0') FROM live_pages p LEFT JOIN live_page_state s ON s.page_id = p.id
             WHERE p.id = ?1 AND p.project_id IS ?2",
            params![page, project],
            |row| {
                Ok(Saved {
                    json: row.get(0)?,
                    version: row.get(1)?,
                })
            },
        )
        .optional()?)
}

/// The project and the version are checked in the transaction that writes. No `if_version`: the
/// last write wins.
pub fn change(
    conn: &Connection,
    page: &str,
    project: Option<&str>,
    change: Change<'_>,
    if_version: Option<&str>,
) -> Result<Changed> {
    let tx = conn.unchecked_transaction()?;
    let here: Option<String> = tx
        .prepare_cached(
            "SELECT coalesce(state_version, '0') FROM live_pages WHERE id = ?1 AND project_id IS ?2",
        )?
        .query_row(params![page, project], |row| row.get(0))
        .optional()?;
    let Some(here) = here else {
        return Ok(Changed::NotHere);
    };
    if if_version.is_some_and(|expected| expected != here) {
        return Ok(Changed::Conflict);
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
    let version = uuid::Uuid::new_v4().to_string();
    tx.execute(
        "UPDATE live_pages SET state_version = ?2 WHERE id = ?1",
        params![page, version],
    )?;
    tx.commit()?;
    Ok(Changed::Done(version))
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::{load, Change, Change::*, Changed};
    use rusqlite::Connection;

    fn change(
        conn: &Connection,
        page: &str,
        project: Option<&str>,
        with: Change<'_>,
    ) -> anyhow::Result<bool> {
        let changed = super::change(conn, page, project, with, None)?;
        Ok(matches!(changed, Changed::Done(_)))
    }

    fn value(conn: &Connection, page: &str, project: Option<&str>) -> Option<Option<String>> {
        load(conn, page, project).unwrap().map(|saved| saved.json)
    }

    #[test]
    fn a_page_that_names_the_save_it_read_never_writes_over_another() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE live_pages (id TEXT PRIMARY KEY, project_id TEXT, state_version TEXT);
             INSERT INTO live_pages VALUES ('page', NULL, NULL);",
        )
        .unwrap();
        conn.execute_batch(include_str!("sql/361_page_state.sql"))
            .unwrap();
        let now = || load(&conn, "page", None).unwrap().unwrap();
        let write =
            |with, version: &str| super::change(&conn, "page", None, with, Some(version)).unwrap();
        let first = now().version;
        let Changed::Done(second) = write(Save("1"), &first) else {
            panic!("the first save was refused");
        };
        // The other tab read before that.
        assert_eq!(write(Save("2"), &first), Changed::Conflict);
        assert_eq!(write(Clear, &first), Changed::Conflict);
        assert_eq!(now().json.as_deref(), Some("1"));
        // Cleared, and the same value again: neither brings an older name back.
        assert!(matches!(write(Clear, &second), Changed::Done(_)));
        assert_eq!(write(Save("2"), &first), Changed::Conflict);
        assert!(change(&conn, "page", None, Save("1")).unwrap());
        assert_eq!(write(Save("2"), &second), Changed::Conflict);
        assert!(matches!(write(Save("2"), &now().version), Changed::Done(_)));
    }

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
            "CREATE TABLE live_pages (id TEXT PRIMARY KEY, project_id TEXT, state_version TEXT);
             INSERT INTO live_pages VALUES ('page', 'p', NULL), ('other', 'p', NULL);",
        )
        .unwrap();
        conn.execute_batch(include_str!("sql/361_page_state.sql"))
            .unwrap();
        let json = r#"{"tile":"🌙","v":1}"#;
        assert!(change(&conn, "page", Some("p"), Save(json)).unwrap());
        drop(conn);
        let conn = open();
        assert_eq!(value(&conn, "page", None), None);
        for action in [Clear, Save("0")] {
            assert!(!change(&conn, "page", None, action).unwrap());
        }
        assert_eq!(value(&conn, "other", Some("p")), Some(None));
        assert_eq!(value(&conn, "page", Some("p")), Some(Some(json.into())));
        conn.execute_batch(
            "DELETE FROM live_pages WHERE id='page';
             INSERT INTO live_pages VALUES ('page', 'p', NULL);",
        )
        .unwrap();
        assert_eq!(value(&conn, "page", Some("p")), Some(None));
    }

    #[test]
    fn a_save_the_disk_refuses_leaves_the_earlier_one() {
        let home = tempfile::tempdir().unwrap();
        let conn = Connection::open(home.path().join("full.db")).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE live_pages (id TEXT PRIMARY KEY, project_id TEXT, state_version TEXT);
             INSERT INTO live_pages VALUES ('page', NULL, NULL);",
        )
        .unwrap();
        conn.execute_batch(include_str!("sql/361_page_state.sql"))
            .unwrap();
        assert!(change(&conn, "page", None, Save("1")).unwrap());
        conn.execute_batch("PRAGMA max_page_count=24").unwrap();
        let large = format!("\"{}\"", "a".repeat(1_000_000));
        assert!(change(&conn, "page", None, Save(&large)).is_err());
        assert_eq!(value(&conn, "page", None), Some(Some("1".into())));
        assert!(change(&conn, "page", None, Save("2")).unwrap());
    }
}
