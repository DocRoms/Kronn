use super::*;
use crate::core::asset_store;
use crate::db::live_pages::{save_revision_in, RevisionEdit};
use crate::db::page_files::Store;
use crate::models::{AssetLimits, LivePageFileChange};

struct Kept {
    conn: Connection,
    dir: tempfile::TempDir,
}

/// Six revisions; each has a file of its own and one they all share.
fn page() -> Kept {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys = ON;
         INSERT INTO live_pages (id, title, slug, data_revision, created_at, updated_at)
         VALUES ('page', 'Page', 'page', 0, '2026-12-31T00:00:00Z', '2026-12-31T00:00:00Z');",
    )
    .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let page = Kept { conn, dir };
    for number in 1..=6 {
        page.save(number);
    }
    page
}

impl Kept {
    fn save(&self, number: u32) {
        let file = |path: &str, content: String| LivePageFileChange {
            path: path.into(),
            content: Some(content),
            ..Default::default()
        };
        let files = [
            file("all.js", "shared".into()),
            file("own.js", format!("own {number}")),
        ];
        let limits = AssetLimits {
            min_free_mb: 0,
            ..Default::default()
        };
        let root = self.dir.path();
        let edit = RevisionEdit {
            html: Some("<h1>0123456789</h1>"),
            files: &files,
            ..Default::default()
        };
        let tx = self.conn.unchecked_transaction().unwrap();
        save_revision_in(&tx, "page", &edit, Some(Store { root, limits })).unwrap();
        tx.commit().unwrap();
    }

    fn revisions(&self) -> Vec<i64> {
        self.conn
            .prepare("SELECT revision FROM live_page_revisions ORDER BY revision")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn stored(&self) -> usize {
        asset_store::old_files(self.dir.path(), std::time::Duration::ZERO).len()
    }

    fn history(&self, asked: Option<u32>) -> LivePageHistory {
        let asked = asked.map_or(Limit::InForce, Limit::Keep);
        of(&self.conn, "page", 0, asked).unwrap().unwrap()
    }

    fn limit(&self, kept: Option<u32>, default: u32) {
        let (conn, root) = (&self.conn, self.dir.path());
        let going = going(conn, "page", kept.unwrap_or(default)).unwrap();
        let done = set_limit(conn, root, "page", kept, default, &seen(&[going])).unwrap();
        assert!(matches!(done, Outcome::Done));
    }

    fn once(&self, said: &RemovableRevisions) -> Outcome {
        remove_before(&self.conn, self.dir.path(), "page", said.before, &said.seen).unwrap()
    }

    /// A launch made on revision `number`, of an action that belongs to `action`.
    fn launched(&self, number: u32, action: u32) {
        self.conn
            .execute_batch(&format!(
                "INSERT INTO live_page_action_launches (id, action_id, binding_key,
                     live_page_revision_id, kind, target_id, target_name, created_at, updated_at)
                 SELECT 'l{number}', 'a{action}', '', id, 'workflow', 'w', 'w', '', ''
                 FROM live_page_revisions WHERE revision = {number};"
            ))
            .unwrap();
    }

    /// An action of revision `number`.
    fn acted(&self, number: u32) {
        self.conn
            .execute_batch(&format!(
                "INSERT INTO live_page_actions (id, live_page_id, live_page_revision_id, action_ref,
                     kind, target_id, target_name, created_at, updated_at)
                 SELECT 'a{number}', 'page', id, 'go', 'workflow', 'w', 'w', '', ''
                 FROM live_page_revisions WHERE revision = {number};"
            ))
            .unwrap();
    }
}

#[test]
fn nothing_goes_until_a_limit_is_chosen() {
    let page = page();
    assert_eq!(apply(&page.conn, page.dir.path(), "page", 0).unwrap(), 0);
    let history = page.history(None);
    assert_eq!((history.revisions, history.kept), (6, None));
    assert_eq!(history.removable, RemovableRevisions::default());
    // Six times the HTML and « own N », « shared » once.
    assert_eq!(history.bytes, 6 * 19 + 6 * 5 + 6);
}

#[test]
fn what_is_announced_is_what_goes() {
    let page = page();
    let said = page.history(Some(2)).removable;
    assert_eq!((said.revisions, said.bytes), (4, 4 * (19 + 5)));
    // A revision saved since changes nothing to what was accepted.
    page.save(7);
    assert!(matches!(page.once(&said), Outcome::Done));
    assert_eq!(page.revisions(), [5, 6, 7]);
    assert_eq!(page.stored(), 4, "three own files and the shared one");
}

#[test]
fn an_artifact_follows_the_setting_or_its_own_limit() {
    let page = page();
    page.limit(Some(4), 1);
    assert_eq!(page.revisions(), [3, 4, 5, 6]);
    page.limit(Some(0), 1);
    assert_eq!(page.revisions(), [3, 4, 5, 6]);
    page.limit(None, 1);
    assert_eq!(page.revisions(), [6]);
}

#[test]
fn the_current_revision_and_those_of_an_action_stay() {
    let page = page();
    page.acted(2);
    page.conn
        .execute_batch(
            "UPDATE live_pages SET current_revision_id =
                 (SELECT id FROM live_page_revisions WHERE revision = 3);",
        )
        .unwrap();
    assert_eq!(page.history(Some(1)).removable.revisions, 3);
    apply(&page.conn, page.dir.path(), "page", 1).unwrap();
    assert_eq!(page.revisions(), [2, 3, 6]);
}

#[test]
fn a_file_the_library_holds_stays() {
    let page = page();
    page.conn
        .execute_batch(
            "INSERT INTO assets (id, name, sha256, size, media_type, created_at, updated_at)
             SELECT 'kept', 'own.js', f.sha256, f.size_bytes, f.media_type, '', ''
             FROM live_page_revision_files f JOIN live_page_revisions r ON r.id = f.revision_id
             WHERE r.revision = 1 AND f.path = 'own.js';",
        )
        .unwrap();
    assert_eq!(page.history(Some(5)).removable.bytes, 19);
    apply(&page.conn, page.dir.path(), "page", 5).unwrap();
    assert_eq!(page.stored(), 7);
}

#[test]
fn a_yes_is_only_for_the_revisions_shown() {
    let page = page();
    page.acted(2);
    page.launched(3, 2);
    let said = page.history(Some(2)).removable;
    assert_eq!((said.revisions, said.before), (2, 5), "1 and 4");
    // The page is saved again and its action follows: 2 is free now, nobody was told.
    page.conn
        .execute_batch(
            "UPDATE live_page_actions SET live_page_revision_id =
                 (SELECT id FROM live_page_revisions WHERE revision = 6);",
        )
        .unwrap();
    assert!(matches!(page.once(&said), Outcome::Changed));
    let (conn, root) = (&page.conn, page.dir.path());
    let limit = |kept, shown: &str| set_limit(conn, root, "page", kept, 2, shown).unwrap();
    assert!(matches!(limit(Some(2), &said.seen), Outcome::Changed));
    // Following a setting that changed elsewhere, believed to remove nothing.
    assert!(matches!(limit(None, ""), Outcome::Changed));
    assert_eq!(page.revisions().len(), 6);
    assert_eq!(page.history(None).kept, None);

    let follow = of(conn, "page", 2, Limit::Follow).unwrap().unwrap();
    assert_eq!(follow.removable.revisions, 3);
    assert!(matches!(limit(None, &follow.removable.seen), Outcome::Done));
    assert_eq!(page.revisions(), [3, 5, 6]);
}

#[test]
fn a_file_two_artifacts_lose_together_counts_once() {
    let page = page();
    page.conn
        .execute_batch(
            "INSERT INTO live_pages (id, title, slug, data_revision, created_at, updated_at,
                 current_revision_id)
             VALUES ('other', 'Other', 'other', 0, '', '', 'o2');
             INSERT INTO live_page_revisions (id, page_id, revision, html, created_at)
             VALUES ('o1', 'other', 1, 'x', ''), ('o2', 'other', 2, 'x', '');
             INSERT INTO live_page_revision_files (revision_id, path, sha256, size_bytes, media_type)
             SELECT 'o1', f.path, f.sha256, f.size_bytes, f.media_type
             FROM live_page_revision_files f JOIN live_page_revisions r ON r.id = f.revision_id
             WHERE r.page_id = 'page' AND r.revision = 1 AND f.path = 'own.js';",
        )
        .unwrap();
    assert_eq!(
        page.history(Some(5)).removable.bytes,
        19,
        "the other has it"
    );
    let both = inherited(&page.conn, 1).unwrap();
    let said = weigh(&page.conn, &both).unwrap();
    assert_eq!((both.len(), said.revisions), (2, 6));
    assert_eq!(said.bytes, 5 * (19 + 5) + 1);
    // One of them gets its own limit: it is no longer part of it.
    page.limit(Some(3), 0);
    assert_eq!(inherited(&page.conn, 1).unwrap().len(), 1);
    // Even when that came after the list was made.
    let (conn, root) = (&page.conn, page.dir.path());
    let gone = |going| remove_inherited(conn, root, going).unwrap();
    assert_eq!(both.iter().map(gone).collect::<Vec<_>>(), [1, 0]);
}
