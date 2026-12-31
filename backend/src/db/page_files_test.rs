use std::path::PathBuf;

use super::*;
use crate::db::live_pages::{get_live_page_revision, save_revision_in, RevisionEdit};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n and the rest of a picture";

struct Page {
    conn: Connection,
    dir: tempfile::TempDir,
}

fn page() -> Page {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    conn.execute_batch(
        "INSERT INTO projects (id, name, path, created_at, updated_at)
         VALUES ('p1', 'one', '/one', '', ''), ('p2', 'two', '/two', '', '');
         INSERT INTO live_pages (id, project_id, title, slug, data_revision, created_at, updated_at)
         VALUES ('page', 'p1', 'Page', 'page', 0, '2026-12-31T00:00:00Z', '2026-12-31T00:00:00Z');",
    )
    .unwrap();
    let page = Page {
        conn,
        dir: tempfile::tempdir().unwrap(),
    };
    page.save(Some("<h1>one</h1>"), vec![]).unwrap();
    page
}

fn change(path: &str) -> LivePageFileChange {
    LivePageFileChange {
        path: path.into(),
        ..Default::default()
    }
}

fn text(path: &str, content: &str) -> LivePageFileChange {
    LivePageFileChange {
        content: Some(content.into()),
        ..change(path)
    }
}

fn replace(path: &str, old: &str, new: &str) -> LivePageFileChange {
    let (old, new) = (old.into(), new.into());
    LivePageFileChange {
        replace: Some(vec![TextReplacement { old, new }]),
        ..change(path)
    }
}

impl Page {
    fn root(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    fn edit(&self, edit: RevisionEdit<'_>) -> Result<crate::models::LivePageRevision> {
        let root = self.root();
        let limits = AssetLimits {
            min_free_mb: 0,
            page_file_mb: 1,
            page_mb: 2,
            ..Default::default()
        };
        let store = Store {
            root: &root,
            limits,
        };
        let tx = self.conn.unchecked_transaction()?;
        let saved = save_revision_in(&tx, "page", &edit, Some(store))?;
        tx.commit()?;
        Ok(saved)
    }

    fn save(
        &self,
        html: Option<&str>,
        files: Vec<LivePageFileChange>,
    ) -> Result<crate::models::LivePageRevision> {
        self.edit(RevisionEdit {
            html,
            files: &files,
            ..Default::default()
        })
    }

    fn refused(&self, files: Vec<LivePageFileChange>) -> String {
        let before: i64 = self.count("live_page_revisions");
        let error = self.save(None, files).expect_err("refused");
        assert!(error.is::<PageFileRefusal>(), "{error}");
        assert_eq!(self.count("live_page_revisions"), before, "nothing saved");
        error.to_string()
    }

    fn count(&self, table: &str) -> i64 {
        let sql = format!("SELECT COUNT(*) FROM {table}");
        self.conn.query_row(&sql, [], |row| row.get(0)).unwrap()
    }

    fn stored(&self) -> usize {
        asset_store::old_files(&self.root(), std::time::Duration::ZERO).len()
    }

    fn library(&self, id: &str, project: Option<&str>, bytes: &[u8]) -> String {
        let limits = AssetLimits {
            min_free_mb: 0,
            ..Default::default()
        };
        let received = Received::from_reader(&self.root(), limits, &mut &bytes[..]).unwrap();
        received.place().unwrap();
        self.conn
            .execute(
                "INSERT INTO assets (id, project_id, sha256, name, media_type, size, creator, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?1, 'image/png', ?4, 'me', '', '')",
                params![id, project, received.sha256, bytes.len() as i64],
            )
            .unwrap();
        received.sha256.clone()
    }
}

fn paths(files: &[LivePageFile]) -> Vec<&str> {
    files.iter().map(|file| file.path.as_str()).collect()
}

#[test]
fn a_revision_names_all_its_files_and_an_edit_adds_only_what_changed() {
    let page = page();
    let first = page
        .save(
            None,
            vec![text("style.css", "p{color:red}"), text("js/app.js", "go()")],
        )
        .unwrap();
    assert_eq!(first.html, "<h1>one</h1>", "the HTML left out is kept");
    assert_eq!(paths(&first.files), ["js/app.js", "style.css"]);
    assert_eq!(page.stored(), 2);

    let second = page
        .save(
            None,
            vec![
                replace("style.css", "red", "blue"),
                replace("index.html", "one", "two"),
            ],
        )
        .unwrap();
    assert_eq!(second.html, "<h1>two</h1>");
    assert_eq!(page.stored(), 3, "one file more");
    let css = &second.files[1];
    assert_eq!(text_of(&page.root(), css).unwrap(), "p{color:blue}");

    // The one before is untouched, and an older one comes back with its files.
    let old = get_live_page_revision(&page.conn, "page", &first.id)
        .unwrap()
        .unwrap();
    assert_eq!(old.files, first.files);
    let restored = page
        .edit(RevisionEdit {
            from: Some(&first.id),
            base: Some(&second.id),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(
        (&restored.html, &restored.files),
        (&first.html, &first.files)
    );
    // A save that knows nothing of files keeps them.
    let kept = crate::db::live_pages::update_live_page_html(&page.conn, "page", "<p>x</p>", None);
    assert_eq!(kept.unwrap().files, first.files);

    let gone = LivePageFileChange {
        delete: true,
        ..change("js/app.js")
    };
    assert_eq!(
        paths(&page.save(None, vec![gone]).unwrap().files),
        ["style.css"]
    );
}

#[test]
fn a_refused_change_saves_nothing_and_says_why() {
    let page = page();
    page.save(None, vec![text("a/b.css", "p{} p{}")]).unwrap();
    for (files, why) in [
        (vec![replace("a/b.css", "p{}", "")], "more than once"),
        (vec![replace("a/b.css", "nowhere", "")], "is not in it"),
        (vec![replace("c.css", "p", "")], "not in this Artifact"),
        (vec![text("A/B.css", "p{}")], "same file"),
        (vec![text("a", "x")], "not accepted"),
        (
            vec![text("a/b.css/c.css", "p{}")],
            "is a file and the folder",
        ),
        (vec![text("../x.css", "p{}")], "'..'"),
        (vec![text("page.html", "<p>")], "only HTML file"),
        (
            vec![text("ok.css", "p{}"), text("x.png", "not a picture")],
            "does not hold",
        ),
        (vec![change("a/b.css")], "exactly one"),
        (
            vec![LivePageFileChange {
                delete: true,
                ..change("index.html")
            }],
            "index.html takes",
        ),
        (
            vec![text("big.css", &"x".repeat(1_000_001))],
            "largest file",
        ),
        (
            (0..3)
                .map(|i| text(&format!("{i}.css"), &format!("{i}").repeat(900_000)))
                .collect(),
            "over 2 MB",
        ),
    ] {
        let said = page.refused(files);
        assert!(said.contains(why), "{said} / {why}");
    }
}

#[test]
fn a_file_of_the_library_stays_readable_after_its_original_is_deleted() {
    let page = page();
    let sha256 = page.library("wall", Some("p1"), PNG);
    page.library(
        "theirs",
        Some("p2"),
        b"\x89PNG\r\n\x1a\n of another project",
    );
    let from = |id: &str| LivePageFileChange {
        asset_id: Some(id.into()),
        ..change("img/wall.png")
    };
    assert!(page
        .refused(vec![from("theirs")])
        .contains("no file 'theirs'"));
    let saved = page.save(None, vec![from("wall")]).unwrap();
    assert_eq!(saved.files[0].media_type, "image/png");
    assert_eq!(saved.files[0].sha256, sha256);

    let root = page.root();
    assert!(super::super::assets::delete(&page.conn, &root, "wall").unwrap());
    let bytes = asset_store::path_of(&root, &sha256).unwrap();
    assert_eq!(std::fs::read(&bytes).unwrap(), PNG);
    let old = asset_store::old_files(&root, std::time::Duration::ZERO);
    super::super::assets::sweep(&page.conn, &root, &old).unwrap();
    assert!(bytes.exists(), "the sweep knows the files of Artifacts");

    assert!(delete_page(&page.conn, &root, "page").unwrap());
    assert!(!bytes.exists());
    assert_eq!(page.count("live_page_revision_files"), 0);
}

/// KT-2062 — asked once, kept by the revisions that say nothing, and taken back with the
/// revision that is restored.
#[test]
fn the_right_to_play_media_belongs_to_each_revision() {
    let page = page();
    let edit = |media, from| {
        page.edit(RevisionEdit {
            media,
            from,
            ..Default::default()
        })
        .unwrap()
    };
    let silent = edit(None, None);
    assert!(!silent.media);
    assert!(edit(Some(true), None).media);
    assert!(page.save(Some("<p>x</p>"), vec![]).unwrap().media);
    assert!(!edit(None, Some(silent.id.as_str())).media);
    let kept = crate::db::live_pages::list_live_page_revisions(&page.conn, "page").unwrap();
    assert_eq!(kept.len(), 5);
    let request = serde_json::json!({"media": "media-src https://a.test"});
    assert!(serde_json::from_value::<crate::models::UpdateLivePageHtmlRequest>(request).is_err());
}
