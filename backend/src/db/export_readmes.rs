//! What the README of an export keeps with the local object (KT-2202). `kind` is the field
//! that holds the object in its export: `workflow`, `artifact`, `quick_prompt`…
use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension};

use crate::core::bundle_readme::{self, Around, Carried, Kept};

pub fn exists(conn: &Connection, kind: &str, id: &str) -> Result<bool> {
    Ok(project_of(conn, kind, id)?.is_some())
}

/// The project of the object `id`, when it is here.
pub fn project_of(conn: &Connection, kind: &str, id: &str) -> Result<Option<Option<String>>> {
    let sql = match kind {
        "workflow" => "SELECT project_id FROM workflows WHERE id = ?1",
        "artifact" => "SELECT project_id FROM live_pages WHERE id = ?1",
        "quick_prompt" => "SELECT project_id FROM quick_prompts WHERE id = ?1",
        "quick_api" => "SELECT project_id FROM quick_apis WHERE id = ?1",
        "quick_exec" => "SELECT project_id FROM quick_execs WHERE id = ?1",
        _ => bail!("no export holds a {kind}"),
    };
    let mut statement = conn.prepare_cached(sql)?;
    Ok(statement.query_row([id], |row| row.get(0)).optional()?)
}

/// What the README of the local object `id` keeps. The first export settles its language;
/// an object that is not here keeps nothing.
pub fn of(conn: &Connection, kind: &str, id: &str, language: &str) -> Result<Kept> {
    let language = bundle_readme::language(language);
    if exists(conn, kind, id)? {
        conn.execute(
            "INSERT OR IGNORE INTO export_readmes (kind, target_id, language) VALUES (?1, ?2, ?3)",
            params![kind, id, language],
        )?;
    }
    let kept = conn
        .query_row(
            "SELECT language, text_before, text_after FROM export_readmes
              WHERE kind = ?1 AND target_id = ?2",
            params![kind, id],
            |row| {
                Ok(Kept {
                    language: row.get(0)?,
                    around: Around {
                        before: row.get(1)?,
                        after: row.get(2)?,
                    },
                })
            },
        )
        .optional()?;
    Ok(kept.unwrap_or_else(|| Kept {
        language: language.into(),
        around: Around::default(),
    }))
}

/// Keeps what the import `content` carries for the copy `id` it just wrote, in the
/// transaction that writes it. An export without a README leaves what is there.
pub fn keep(conn: &Connection, kind: &str, id: &str, content: &str) -> Result<()> {
    match bundle_readme::carried(content)? {
        Some(Carried {
            language,
            around: Some(around),
        }) => set(conn, kind, id, &Kept { language, around }),
        // No README came: what people wrote in the one of this copy stays.
        Some(Carried { language, .. }) => {
            let around = of(conn, kind, id, &language)?.around;
            set(conn, kind, id, &Kept { language, around })
        }
        None => Ok(()),
    }
}

/// Keeps `kept` for the object `id`.
pub fn set(conn: &Connection, kind: &str, id: &str, kept: &Kept) -> Result<()> {
    conn.execute(
        "INSERT INTO export_readmes (kind, target_id, language, text_before, text_after)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(kind, target_id) DO UPDATE SET language = excluded.language,
             text_before = excluded.text_before, text_after = excluded.text_after",
        params![
            kind,
            id,
            bundle_readme::language(&kept.language),
            kept.around.before,
            kept.around.after
        ],
    )?;
    Ok(())
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;

    #[test]
    fn a_readme_follows_its_object_and_only_one_that_is_here() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        let count = || -> i64 {
            let sql = "SELECT COUNT(*) FROM export_readmes";
            conn.query_row(sql, [], |row| row.get(0)).unwrap()
        };
        assert_eq!(of(&conn, "artifact", "p", "es").unwrap().language, "es");
        assert_eq!(count(), 0);
        conn.execute_batch(
            "INSERT INTO live_pages (id, title, slug, current_revision_id, created_at, updated_at)
             VALUES ('p', 'P', 'p', 'r', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
        )
        .unwrap();
        of(&conn, "artifact", "p", "es").unwrap();
        assert_eq!(of(&conn, "artifact", "p", "fr").unwrap().language, "es");
        let content = r#"{"readme": {"language": "zh", "before": "a\r\n", "after": "b"}}"#;
        keep(&conn, "artifact", "p", content).unwrap();
        keep(&conn, "artifact", "p", "{}").unwrap();
        let kept = of(&conn, "artifact", "p", "fr").unwrap();
        assert_eq!(
            (kept.language.as_str(), kept.around.before.as_str()),
            ("zh", "a\r\n")
        );
        let long = "a".repeat(bundle_readme::MAX_AROUND + 1);
        let content =
            format!(r#"{{"readme": {{"language": "en", "before": "{long}", "after": ""}}}}"#);
        assert!(keep(&conn, "artifact", "p", &content).is_err());
        assert_eq!(of(&conn, "artifact", "p", "fr").unwrap(), kept);
        // An export whose README is gone takes nothing from the one of this copy.
        keep(&conn, "artifact", "p", r#"{"readme": {"language": "en"}}"#).unwrap();
        assert_eq!(
            of(&conn, "artifact", "p", "fr").unwrap().around,
            kept.around
        );
        conn.execute("DELETE FROM live_pages WHERE id = 'p'", [])
            .unwrap();
        assert_eq!(count(), 0);
    }
}
