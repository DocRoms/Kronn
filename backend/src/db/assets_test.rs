use super::*;
use crate::core::asset_store::path_of;

struct Library {
    conn: Connection,
    dir: tempfile::TempDir,
}

const LIMITS: AssetLimits = AssetLimits {
    file_mb: 2,
    scope_mb: 3,
    min_free_mb: 0,
};

impl Library {
    fn new() -> Self {
        let conn = Connection::open_in_memory().expect("base");
        conn.execute_batch("PRAGMA foreign_keys = ON;").expect("fk");
        crate::db::migrations::run(&conn).expect("migrations");
        for project in ["p1", "p2"] {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES (?1, ?1, '/x/' || ?1, '', '')",
                [project],
            )
            .expect("project");
        }
        Self {
            conn,
            dir: tempfile::tempdir().expect("dir"),
        }
    }

    fn try_add(&self, bytes: &[u8], project: Option<&str>, name: &str) -> Result<AssetAdded> {
        self.add_from(
            bytes,
            project,
            name,
            Origin::new(AssetSourceKind::Upload, ""),
        )
    }

    fn add_from(
        &self,
        bytes: &[u8],
        project: Option<&str>,
        name: &str,
        origin: Origin,
    ) -> Result<AssetAdded> {
        let received = Received::from_reader(self.dir.path(), LIMITS, &mut &bytes[..])?;
        add(
            &self.conn,
            &received,
            &NewAsset {
                project_id: project.map(str::to_string),
                name: name.into(),
                declared_type: Some("text/html".into()),
                tags: vec!["Decor".into()],
                creator: "me".into(),
                origin,
            },
            Utc::now(),
        )
    }

    fn add(&self, bytes: &[u8], project: Option<&str>, name: &str) -> Asset {
        self.try_add(bytes, project, name).expect("added").asset
    }

    fn on_disk(&self, asset: &Asset) -> bool {
        path_of(self.dir.path(), &asset.sha256)
            .expect("path")
            .exists()
    }

    fn names(&self, filter: AssetFilter, viewer: &Viewer) -> Vec<String> {
        let filter = AssetFilter {
            limit: 50,
            ..filter
        };
        let mut names: Vec<String> = list(&self.conn, &filter, viewer)
            .expect("list")
            .assets
            .into_iter()
            .map(|asset| asset.name)
            .collect();
        names.sort();
        names
    }
}

fn made_from(job: &str, discussion: &str, prompt: &str) -> Origin {
    Origin {
        discussion_id: Some(discussion.into()),
        prompt: Some(prompt.into()),
        recipe_json: Some("{}".into()),
        ..Origin::new(AssetSourceKind::MediaJob, job)
    }
}

fn agent(project: &str, discussion: &str) -> Viewer {
    Viewer::Agent {
        projects: vec![project.into()],
        discussions: vec![discussion.into()],
    }
}

#[test]
fn the_same_content_is_one_file_with_all_its_origins() {
    let library = Library::new();
    for (project, name) in [(Some("p1"), "a.html"), (None, "g.html")] {
        let first = library.try_add(b"<p>same", project, name).unwrap();
        assert!(!first.already_there);
        let again = library
            .add_from(
                b"<p>same",
                project,
                "other.html",
                made_from("job-1", "d", "a wall"),
            )
            .unwrap();
        assert!(again.already_there);
        assert_eq!(again.asset.id, first.asset.id);
        assert_eq!(again.asset.name, name);
        assert_eq!(again.asset.sources.len(), 2);
        assert_eq!(usage(&library.conn, project, LIMITS).unwrap().files, 1);
    }
}

#[test]
fn a_full_space_refuses_and_removes_nothing() {
    let library = Library::new();
    let kept = library.add(&vec![1u8; 1_900_000], Some("p1"), "one");
    let refused = library
        .try_add(&vec![2u8; 1_900_000], Some("p1"), "two")
        .unwrap_err();
    assert_eq!(
        refused.downcast_ref::<AssetRefusal>(),
        Some(&AssetRefusal::SpaceFull {
            used_mb: 1,
            limit_mb: 3
        })
    );
    assert!(library.on_disk(&kept));
    // The same content costs nothing, and another space has its own limit.
    assert!(library
        .try_add(&vec![1u8; 1_900_000], Some("p1"), "one")
        .is_ok());
    assert!(library.try_add(&vec![2u8; 1_900_000], None, "two").is_ok());
}

#[test]
fn bytes_go_with_the_last_space_that_names_them() {
    let library = Library::new();
    let mine = library.add(b"shared", Some("p1"), "mine");
    let copy = copy_to(&library.conn, &mine.id, None, "me", LIMITS, Utc::now())
        .unwrap()
        .unwrap();
    assert!(!copy.already_there);
    assert!(delete(&library.conn, library.dir.path(), &mine.id).unwrap());
    assert!(library.on_disk(&copy.asset));
    assert!(delete(&library.conn, library.dir.path(), &copy.asset.id).unwrap());
    assert!(!library.on_disk(&copy.asset));
    assert!(!delete(&library.conn, library.dir.path(), &copy.asset.id).unwrap());
}

#[test]
fn a_copy_does_not_say_where_the_original_came_from() {
    let library = Library::new();
    let made = library
        .add_from(
            b"made",
            Some("p1"),
            "wall",
            made_from("job", "d1", "secret wall"),
        )
        .unwrap()
        .asset;
    let copy = copy_to(&library.conn, &made.id, None, "me", LIMITS, Utc::now())
        .unwrap()
        .unwrap()
        .asset;
    assert_eq!(copy.sources.len(), 1);
    assert_eq!(copy.sources[0].kind, AssetSourceKind::Copy);
    assert_eq!(copy.sources[0].prompt, None);
    assert_eq!(copy.sources[0].discussion_id, None);
}

#[test]
fn a_texture_made_to_tile_stays_one_in_a_copy_and_in_general() {
    let library = Library::new();
    let origin = Origin {
        recipe_json: Some(r#"{"seamless":true}"#.into()),
        ..made_from("job", "d1", "wall")
    };
    let made = library.add_from(b"tile", Some("p1"), "wall", origin);
    let made = made.unwrap().asset;
    assert!(made.seamless);
    // General holds the same content, from a source that says nothing of it.
    assert!(!library.add(b"tile", None, "plain").seamless);
    let copied = copy_to(
        &library.conn,
        &made.id,
        Some("p2"),
        "me",
        LIMITS,
        Utc::now(),
    );
    let copied = copied.unwrap().unwrap().asset;
    assert!(copied.seamless && copied.sources[0].recipe_json.is_none());
    library
        .conn
        .execute("DELETE FROM projects WHERE id = 'p1'", [])
        .unwrap();
    let general = all(&library.conn).unwrap();
    let general = general.iter().find(|a| a.project_id.is_none()).unwrap();
    assert!(general.seamless, "{general:?}");
}

#[test]
fn an_agent_neither_reads_nor_searches_the_prompt_of_another_room() {
    let library = Library::new();
    library
        .add_from(b"g", None, "general", made_from("j1", "d1", "castle"))
        .unwrap();
    library
        .add_from(b"p", Some("p1"), "project", made_from("j2", "d2", "castle"))
        .unwrap();
    let castle = || AssetFilter {
        query: Some("CASTLE".into()),
        ..Default::default()
    };
    assert_eq!(
        library.names(castle(), &Viewer::Owner),
        ["general", "project"]
    );
    assert_eq!(library.names(castle(), &agent("p1", "dx")), ["project"]);
    assert_eq!(library.names(castle(), &agent("p2", "d1")), ["general"]);
    let all = AssetFilter {
        limit: 10,
        ..Default::default()
    };
    let seen = list(&library.conn, &all, &agent("p1", "dx")).unwrap();
    for asset in seen.assets {
        let shown = asset.project_id.is_some();
        assert_eq!(asset.sources[0].prompt.is_some(), shown);
        assert_eq!(asset.sources[0].source_id.is_some(), shown);
        assert_eq!(asset.sources[0].recipe_json.is_some(), shown);
    }
}

#[test]
fn filters_combine_and_pages_follow_each_other() {
    let library = Library::new();
    library.add(b"\x89PNG\r\n\x1a\n1", Some("p1"), "50% wall.png");
    library.add(b"\x89PNG\r\n\x1a\n22", None, "door.png");
    library.add(b"plain", Some("p2"), "note");
    let owner = Viewer::Owner;
    let named = |filter| library.names(filter, &owner);
    let spaces = |spaces: Vec<Option<String>>| AssetFilter {
        spaces: Some(spaces),
        ..Default::default()
    };
    assert_eq!(
        named(spaces(vec![Some("p1".into()), None])),
        ["50% wall.png", "door.png"]
    );
    assert!(named(spaces(vec![])).is_empty());
    let kind = |kind: &str| AssetFilter {
        media_type: Some(kind.into()),
        ..Default::default()
    };
    assert_eq!(named(kind("image")).len(), 2);
    assert_eq!(named(kind("text/html")), ["note"]);
    let query = |query: &str| AssetFilter {
        query: Some(query.into()),
        ..Default::default()
    };
    assert_eq!(named(query("% wall")), ["50% wall.png"]);
    assert_eq!(named(query("decor door")), ["door.png"]);
    assert_eq!(
        named(AssetFilter {
            tag: Some(" DECOR ".into()),
            max_size: Some(9),
            ..Default::default()
        }),
        ["50% wall.png", "note"]
    );
    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let filter = AssetFilter {
            limit: 1,
            cursor,
            ..Default::default()
        };
        let page = list(&library.conn, &filter, &owner).unwrap();
        seen.extend(page.assets.into_iter().map(|asset| asset.id));
        cursor = page.next_cursor;
        if cursor.is_none() {
            break;
        }
    }
    seen.sort();
    seen.dedup();
    assert_eq!(seen.len(), 3);
}

#[test]
fn a_deleted_project_leaves_its_files_to_general() {
    let library = Library::new();
    library.add(b"both", None, "general name");
    library
        .add_from(b"both", Some("p1"), "twin", made_from("j", "d", "p"))
        .unwrap();
    let alone = library.add(b"alone", Some("p1"), "alone");
    library
        .conn
        .execute("DELETE FROM projects WHERE id = 'p1'", [])
        .unwrap();
    let general = AssetFilter {
        spaces: Some(vec![None]),
        ..Default::default()
    };
    assert_eq!(
        library.names(general, &Viewer::Owner),
        ["alone", "general name"]
    );
    let kept = get(&library.conn, &alone.id).unwrap().unwrap();
    assert_eq!(kept.project_id, None);
    let sha: Vec<Asset> = list(
        &library.conn,
        &AssetFilter {
            query: Some("general".into()),
            limit: 5,
            ..Default::default()
        },
        &Viewer::Owner,
    )
    .unwrap()
    .assets;
    assert_eq!(sha[0].sources.len(), 2);
}

#[test]
fn a_type_is_what_the_bytes_prove() {
    let library = Library::new();
    let png = library.add(b"\x89PNG\r\n\x1a\nx", None, "page.html");
    assert_eq!(png.media_type, "image/png");
    let received =
        Received::from_reader(library.dir.path(), LIMITS, &mut &b"<script>"[..]).unwrap();
    assert_eq!(media_type(&received, Some("image/png")), UNKNOWN_TYPE);
    assert_eq!(media_type(&received, Some("text/html")), "text/html");
}

#[test]
fn the_sweep_keeps_every_file_a_space_names() {
    let library = Library::new();
    let kept = library.add(b"kept", None, "kept");
    let lost = Received::from_reader(library.dir.path(), LIMITS, &mut &b"lost"[..]).unwrap();
    lost.place().unwrap();
    let root = library.dir.path();
    assert!(asset_store::old_files(root, asset_store::ORPHAN_AGE).is_empty());
    let old = asset_store::old_files(root, std::time::Duration::ZERO);
    assert_eq!(old.len(), 2);
    assert_eq!(sweep(&library.conn, root, &old).unwrap(), 1);
    assert!(library.on_disk(&kept));
    assert!(!path_of(root, &lost.sha256).unwrap().exists());
}

#[test]
fn names_and_tags_are_cleaned() {
    assert_eq!(clean_name("../../etc/pass\nwd"), "passwd");
    assert_eq!(clean_name("  "), "file");
    let tags: Vec<String> = ["A", " a ", "", "b"].map(String::from).into();
    assert_eq!(clean_tags(&tags), ["a", "b"]);
}

#[test]
fn two_sessions_that_add_the_same_file_are_two_origins() {
    let library = Library::new();
    let by = |session: i64| Origin {
        discussion_id: Some("d".into()),
        cli_session: Some(session),
        ..Origin::new(AssetSourceKind::Agent, "")
    };
    for session in [1, 2, 2] {
        library
            .add_from(b"same", Some("p1"), "a.bin", by(session))
            .unwrap();
    }
    let page = list(
        &library.conn,
        &AssetFilter {
            limit: 5,
            ..Default::default()
        },
        &Viewer::Owner,
    )
    .unwrap();
    let sessions: Vec<_> = page.assets[0]
        .sources
        .iter()
        .map(|source| source.cli_session)
        .collect();
    assert_eq!(sessions, [Some(1), Some(2)]);
    let mut seen = page.assets[0].clone();
    redact(&mut seen, &agent("p2", "other"));
    assert!(seen
        .sources
        .iter()
        .all(|source| source.cli_session.is_none()));
}

#[test]
fn a_description_is_kept_searched_and_copied() {
    let library = Library::new();
    let asset = library.add(b"wall", Some("p1"), "x.bin");
    let said = "Mur nord\u{7}\nde la fosse";
    let changed = update(&library.conn, &asset.id, None, Some(said), None, Utc::now())
        .unwrap()
        .unwrap();
    assert_eq!(changed.description, "Mur nord\nde la fosse");
    assert_eq!(
        (changed.name, changed.tags),
        (asset.name.clone(), asset.tags.clone())
    );
    let found = library.names(
        AssetFilter {
            query: Some("fosse".into()),
            limit: 5,
            ..Default::default()
        },
        &Viewer::Owner,
    );
    assert_eq!(found, ["x.bin"]);
    let copy = copy_to(&library.conn, &asset.id, None, "user", LIMITS, Utc::now())
        .unwrap()
        .unwrap();
    assert_eq!(copy.asset.description, "Mur nord\nde la fosse");
}

#[test]
fn only_what_is_nowhere_in_the_library_is_an_older_generation() {
    let library = Library::new();
    library
        .conn
        .execute_batch(
            "INSERT INTO discussions (id, title, project_id, created_at, updated_at)
             VALUES ('d', 'Room', 'p1', '', ''), ('g', 'General room', NULL, '', '');
             UPDATE _migrations SET applied_at = '2026-06-01 00:00:00' WHERE name = '354_assets';",
        )
        .unwrap();
    for (job, room, made, error) in [
        ("old", "d", "2026-05-01T00:00:00+00:00", None),
        ("old-general", "g", "2026-05-02T00:00:00+00:00", None),
        ("held", "d", "2026-05-03T00:00:00+00:00", None),
        ("removed", "d", "2026-07-01T00:00:00+00:00", None),
        ("refused", "d", "2026-07-02T00:00:00+00:00", Some("full")),
    ] {
        library
            .conn
            .execute(
                "INSERT INTO context_files (id, discussion_id, filename, disk_path)
                 VALUES (?1, ?2, ?1, '/x/' || ?1)",
                params![job, room],
            )
            .unwrap();
        library
            .conn
            .execute(
                "INSERT INTO media_jobs (id, modality, connection_id, model, prompt, status,
                     scheduled_at, deadline_at, created_at, updated_at, completed_at,
                     context_file_id, library_error)
                 VALUES (?1, 'image', 'c', 'm', 'p', 'completed', ?2, ?2, ?2, ?2, ?2, ?1, ?3)",
                params![job, made, error],
            )
            .unwrap();
    }
    library
        .add_from(b"held", Some("p1"), "held", made_from("held", "d", "p"))
        .unwrap();
    let ids = |space| -> Vec<String> {
        older(&library.conn, space)
            .unwrap()
            .into_iter()
            .map(|file| file.file_id)
            .collect()
    };
    assert_eq!(ids(None), ["old", "old-general", "refused"]);
    assert_eq!(ids(Some(None)), ["old-general"]);
    assert_eq!(ids(Some(Some("p1"))), ["old", "refused"]);
}

#[test]
fn a_generation_brought_in_late_keeps_its_own_date() {
    let library = Library::new();
    let origin = Origin {
        made_at: Some("2026-05-01T10:00:00+00:00".into()),
        ..made_from("job", "gone", "a wall")
    };
    let asset = library
        .add_from(b"late", Some("p1"), "late", origin)
        .unwrap()
        .asset;
    assert_eq!(asset.created_at, "2026-05-01T10:00:00+00:00");
    assert_ne!(asset.sources[0].created_at, asset.created_at);
    let named = origins(&library.conn, &asset).unwrap();
    assert_eq!(named[0].discussion_title, None);
    assert_eq!(named[0].source.discussion_id.as_deref(), Some("gone"));
}
