//! The whole Kronn leaves through its route and comes back through its route.

use super::*;
use crate::db::live_pages::{save_revision_in, RevisionEdit};
use crate::db::page_files::Store;
use crate::models::{ImportResult, LivePageFileChange};
use crate::AppState;
use axum::extract::{FromRequest, Multipart, State};

const PAGE: &str = "0b6f0f3e-5d9a-4a5e-9d53-3a2f6a1f0001";
const OTHER: &str = "0b6f0f3e-5d9a-4a5e-9d53-3a2f6a1f0002";
const TABLES: [&str; 10] = [
    "live_pages",
    "live_page_revisions",
    "live_page_revision_files",
    "live_page_datasets",
    "live_page_dataset_points",
    "live_page_state",
    "live_page_slug_aliases",
    "live_page_discussion_links",
    "live_page_actions",
    "live_page_action_launches",
];

/// A Kronn of its own: its database, and its folder for the files.
struct Kronn {
    state: AppState,
    home: tempfile::TempDir,
}

fn kronn() -> Kronn {
    let home = tempfile::tempdir().unwrap();
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    let mut config = crate::core::config::default_config();
    config.encryption_secret = Some("0123456789abcdef0123456789abcdef".into());
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(config));
    let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
    Kronn { state, home }
}

impl Kronn {
    fn here(&self) {
        crate::core::child_env::set_var("KRONN_DATA_DIR", self.home.path());
    }

    async fn run<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Connection) -> anyhow::Result<T> + Send + 'static,
    ) -> T {
        self.here();
        self.state.db.with_conn(work).await.unwrap()
    }

    async fn export(&self) -> (Vec<u8>, String) {
        self.here();
        let answer = crate::api::setup::export_data(State(self.state.clone())).await;
        let header = answer.headers().get("x-kronn-export-warning");
        let warning = header
            .map_or("", |value| value.to_str().unwrap())
            .to_string();
        let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
        (body.unwrap().to_vec(), warning)
    }

    async fn import(&self, archive: &[u8]) -> Result<ImportResult, String> {
        self.here();
        let mut body = b"--XX\r\nContent-Disposition: form-data; name=\"file\"; \
            filename=\"kronn.zip\"\r\n\r\n"
            .to_vec();
        body.extend_from_slice(archive);
        body.extend_from_slice(b"\r\n--XX--\r\n");
        let request = axum::http::Request::builder()
            .method("POST")
            .header("content-type", "multipart/form-data; boundary=XX")
            .body(axum::body::Body::from(body))
            .unwrap();
        let multipart = Multipart::from_request(request, &()).await.unwrap();
        let answer = crate::api::setup::import_data(State(self.state.clone()), multipart).await;
        answer.0.data.ok_or(answer.0.error.unwrap_or_default())
    }

    /// Every row of the tables of pages, in a stable order.
    async fn rows(&self) -> Vec<(String, Vec<String>)> {
        self.run(|conn| {
            let read = |table: &str| -> anyhow::Result<Vec<String>> {
                let mut statement = conn.prepare(&format!("SELECT * FROM {table}"))?;
                let names: Vec<_> = statement.column_names().collect();
                // A page put back holds another save than the one a browser last read.
                let columns: Vec<usize> = (0..names.len())
                    .filter(|at| names[*at] != "state_version")
                    .collect();
                let mut rows = statement
                    .query_map([], |row| {
                        columns
                            .iter()
                            .map(|at| row.get::<_, rusqlite::types::Value>(*at))
                            .collect::<rusqlite::Result<Vec<_>>>()
                            .map(|row| format!("{row:?}"))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                rows.sort();
                Ok(rows)
            };
            let all = TABLES
                .iter()
                .map(|table| Ok((table.to_string(), read(table)?)));
            all.collect()
        })
        .await
    }

    async fn save(&self, page: &'static str, html: &'static str, files: &[(&str, &str)]) {
        let root = self.home.path().join("assets");
        let files: Vec<_> = files
            .iter()
            .map(|(path, content)| LivePageFileChange {
                path: path.to_string(),
                content: Some(content.to_string()),
                ..Default::default()
            })
            .collect();
        self.run(move |conn| {
            let edit = RevisionEdit {
                html: Some(html),
                files: &files,
                agent: Some("ClaudeCode"),
                media: Some(html.contains("audio")),
                ..Default::default()
            };
            let limits = AssetLimits {
                min_free_mb: 0,
                ..AssetLimits::default()
            };
            let store = Store {
                root: &root,
                limits,
            };
            save_revision_in(conn, page, &edit, Some(store))?;
            Ok(())
        })
        .await;
    }
}

/// A project, a room, and a page of three revisions with all a page may have.
async fn with_a_page() -> Kronn {
    let kronn = kronn();
    kronn
        .run(|conn| {
            conn.execute_batch(&format!(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                     VALUES ('p1', 'One', '/nowhere/one', '2026-12-01T00:00:00+00:00', '2026-12-01T00:00:00+00:00');
                 INSERT INTO discussions (id, title, project_id, created_at, updated_at)
                     VALUES ('room', 'Room', 'p1', '2026-12-01T00:00:00+00:00', '2026-12-01T00:00:00+00:00');
                 INSERT INTO live_pages (id, project_id, title, slug, data_revision, created_at,
                         updated_at, last_published_at, pinned, declared_embed_origins, revisions_kept)
                     VALUES ('{PAGE}', 'p1', 'Board', 'board', 7, '2026-12-02T00:00:00+00:00',
                         '2026-12-02T00:00:00+00:00', '2026-12-03T00:00:00+00:00', 1,
                         '[\"https://example.com\"]', 30);
                 INSERT INTO live_page_slug_aliases VALUES ('old-board', '{PAGE}', '2026-12-02T00:00:00+00:00');
                 INSERT INTO live_page_discussion_links (page_id, discussion_id, relation, created_at)
                     VALUES ('{PAGE}', 'room', 'created_from', '2026-12-02T00:00:00+00:00');
                 INSERT INTO live_page_datasets (id, page_id, name, kind, current_json, schema_json,
                         max_points, max_age_days, updated_at)
                     VALUES ('d1', '{PAGE}', 'now', 'snapshot', '{{\"b\":1.50,\"a\":[1,2]}}', NULL, 10, NULL,
                             '2026-12-03T00:00:00+00:00'),
                            ('d2', '{PAGE}', 'visits', 'time_series', NULL, '{{\"type\":\"object\"}}', 90, 30,
                             '2026-12-03T00:00:00+00:00');
                 INSERT INTO live_page_dataset_points (id, dataset_id, observed_at, payload_json, dedupe_key, created_at)
                     VALUES ('pt1', 'd2', '2026-12-03T00:00:00+00:00', '{{\"n\":1}}', 'k1', '2026-12-03T00:00:00+00:00'),
                            ('pt2', 'd2', '2026-12-04T00:00:00+00:00', '{{\"n\":2}}', NULL, '2026-12-04T00:00:00+00:00');
                 INSERT INTO live_page_state VALUES ('{PAGE}', '{{\"half\":\"\\ud83d\",\"v\":3}}', '2026-12-05T00:00:00+00:00');"
            ))?;
            Ok(())
        })
        .await;
    kronn
        .save(PAGE, "<h1>one</h1>", &[("js/app.js", "let a = 1")])
        .await;
    kronn
        .save(PAGE, "<h1>two</h1><audio></audio>", &[("css/a.css", "a{}")])
        .await;
    kronn
        .save(PAGE, "<h1>one</h1>", &[("js/app.js", "let a = 3")])
        .await;
    kronn
}

fn entries(archive: &[u8]) -> Vec<String> {
    let archive = zip::ZipArchive::new(std::io::Cursor::new(archive)).unwrap();
    let names = archive.file_names().map(|name| name.unwrap().into_owned());
    names.collect()
}

/// The archive with one entry changed, or taken out.
fn changed(archive: &[u8], name: &str, change: impl Fn(Vec<u8>) -> Option<Vec<u8>>) -> Vec<u8> {
    let mut from = zip::ZipArchive::new(std::io::Cursor::new(archive)).unwrap();
    let mut to = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for entry in entries(archive) {
        let mut bytes = Vec::new();
        let mut read = from.by_name(&entry).unwrap();
        read.read_to_end(&mut bytes).unwrap();
        let kept = if entry.starts_with(name) {
            change(bytes)
        } else {
            Some(bytes)
        };
        if let Some(bytes) = kept {
            to.start_file(entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            to.write_all(&bytes).unwrap();
        }
    }
    to.finish().unwrap().into_inner()
}

#[tokio::test]
async fn every_page_comes_back_the_same_in_an_empty_kronn() {
    let from = with_a_page().await;
    let sent = from.rows().await;
    let (archive, warning) = from.export().await;
    assert!(!warning.contains("artifact"), "{warning}");
    let names = entries(&archive);
    let count = |prefix: &str| names.iter().filter(|name| name.starts_with(prefix)).count();
    assert_eq!(
        (count(HTML), count("library/")),
        (2, 3),
        "each content once: {names:?}"
    );

    let to = kronn();
    let done = to.import(&archive).await.unwrap();
    assert_eq!(
        (done.artifacts_added, done.artifacts_kept.len()),
        (1, 0),
        "{done:?}"
    );
    assert_eq!(to.rows().await, sent);
    let texts = to
        .run(|conn| {
            let root = asset_store::root()?;
            let page = pages::read(conn, PAGE)?;
            let newest = &page.revisions[2].revision;
            let read = newest.files.iter().map(|file| {
                let path = asset_store::path_of(&root, &file.sha256)?;
                Ok((file.path.clone(), std::fs::read_to_string(path)?))
            });
            read.collect::<anyhow::Result<Vec<_>>>()
        })
        .await;
    let expected = [("css/a.css", "a{}"), ("js/app.js", "let a = 3")];
    assert_eq!(
        texts,
        expected.map(|(path, text)| (path.to_string(), text.to_string()))
    );
}

#[tokio::test]
async fn an_import_leaves_the_pages_here_as_they_are() {
    let kronn = with_a_page().await;
    let (archive, _) = kronn.export().await;
    // Since the backup: a change, and a page that holds the slug of nobody's yet.
    kronn.save(PAGE, "<h1>later</h1>", &[]).await;
    kronn
        .run(|conn| {
            conn.execute_batch(&format!(
                "INSERT INTO live_pages (id, project_id, title, slug, created_at, updated_at)
                     VALUES ('{OTHER}', 'p1', 'Later', 'later', '2026-12-09T00:00:00+00:00', '2026-12-09T00:00:00+00:00');
                 INSERT INTO live_page_discussion_links (page_id, discussion_id, relation, created_at)
                     VALUES ('{OTHER}', 'room', 'attached', '2026-12-09T00:00:00+00:00');"
            ))?;
            Ok(())
        })
        .await;
    kronn.save(OTHER, "<h1>mine</h1>", &[]).await;
    kronn
        .run(|conn| {
            conn.execute_batch(&format!(
                "INSERT INTO live_page_actions (id, live_page_id, live_page_revision_id, action_ref,
                         kind, target_id, target_name, project_id, created_at, updated_at)
                     SELECT 'act', page_id, id, 'go', 'workflow', 'w', 'w', 'p1', '', ''
                       FROM live_page_revisions WHERE page_id = '{OTHER}';
                 INSERT INTO live_page_action_launches (id, action_id, binding_key,
                         live_page_revision_id, kind, target_id, target_name, project_id,
                         result_discussion_id, created_at, updated_at)
                     SELECT 'launch', 'act', '', id, 'workflow', 'w', 'w', 'p1', 'room', '', ''
                       FROM live_page_revisions WHERE page_id = '{OTHER}';"
            ))?;
            Ok(())
        })
        .await;
    let before = kronn.rows().await;
    let done = kronn.import(&archive).await.unwrap();
    assert_eq!(
        (done.artifacts_added, done.artifacts_kept),
        (0, vec!["Board".to_string()])
    );
    assert_eq!(kronn.rows().await, before, "project and room included");

    // Gone, and its slug taken since: it comes back at another one.
    kronn
        .run(|conn| {
            conn.execute("DELETE FROM live_pages WHERE id = ?1", [PAGE])?;
            conn.execute(
                "UPDATE live_pages SET slug = 'board' WHERE id = ?1",
                [OTHER],
            )?;
            Ok(())
        })
        .await;
    let done = kronn.import(&archive).await.unwrap();
    assert_eq!(done.artifacts_added, 1);
    assert!(
        done.warnings.iter().any(|w| w.contains("board-2")),
        "{:?}",
        done.warnings
    );
}

#[tokio::test]
async fn a_damaged_archive_changes_nothing() {
    let from = with_a_page().await;
    let (archive, _) = from.export().await;
    let to = kronn();
    let flip = |mut bytes: Vec<u8>| {
        bytes[0] ^= 1;
        Some(bytes)
    };
    let page = |change: &'static (dyn Fn(&mut serde_json::Value) + Sync)| {
        move |bytes: Vec<u8>| {
            let mut page = serde_json::from_slice(&bytes).unwrap();
            change(&mut page);
            Some(serde_json::to_vec(&page).unwrap())
        }
    };
    let wrong = [
        changed(&archive, HTML, flip),
        changed(&archive, HTML, |_| None),
        changed(&archive, "library/", flip),
        changed(&archive, PAGES, |_| None),
        changed(
            &archive,
            PAGES,
            page(&|page| page["revisions"][0]["files"][0]["path"] = "../a.js".into()),
        ),
        changed(
            &archive,
            PAGES,
            page(&|page| page["revisions"][0]["files"][0]["media_type"] = "text/html".into()),
        ),
        changed(
            &archive,
            PAGES,
            page(&|page| page["page"]["current_revision_id"] = "none".into()),
        ),
        changed(
            &archive,
            PAGES,
            page(&|page| page["state"]["value_json"] = "{".into()),
        ),
        // The third revision names the same file as the first.
        changed(
            &archive,
            PAGES,
            page(&|page| {
                let first = page["revisions"][0]["files"][0].clone();
                page["revisions"][2]["files"] = serde_json::json!([first]);
                page["revisions"][2]["files"][0]["media_type"] = "text/html".into();
            }),
        ),
        changed(
            &archive,
            PAGES,
            page(&|page| page["datasets"][1]["id"] = page["datasets"][0]["id"].clone()),
        ),
        changed(
            &archive,
            PAGES,
            page(&|page| {
                let id = page["datasets"][1]["points"][0]["id"].clone();
                page["datasets"][1]["points"][1]["id"] = id;
            }),
        ),
        changed(
            &archive,
            PAGES,
            page(&|page| page["datasets"][1]["points"][1]["dedupe_key"] = "k1".into()),
        ),
        changed(
            &archive,
            PAGES,
            page(&|page| {
                let link = page["discussions"][0].clone();
                page["discussions"].as_array_mut().unwrap().push(link);
            }),
        ),
    ];
    for (at, archive) in wrong.iter().enumerate() {
        let refused = to.import(archive).await.expect_err(&format!("case {at}"));
        assert!(!refused.contains("UNIQUE"), "case {at}: {refused}");
    }
    let projects = |conn: &Connection| {
        Ok(conn.query_row("SELECT COUNT(*) FROM projects", [], |row| {
            row.get::<_, i64>(0)
        })?)
    };
    assert_eq!(to.run(projects).await, 0);
    assert!(to.rows().await.iter().all(|(_, rows)| rows.is_empty()));
}

#[tokio::test]
async fn a_file_missing_here_is_named_on_both_sides() {
    let from = with_a_page().await;
    from.run(|conn| {
        let root = asset_store::root()?;
        let page = pages::read(conn, PAGE)?;
        let file = &page.revisions[0].revision.files[0];
        Ok(std::fs::remove_file(asset_store::path_of(
            &root,
            &file.sha256,
        )?)?)
    })
    .await;
    let (archive, warning) = from.export().await;
    assert!(warning.contains("artifact-files-missing"), "{warning}");
    let to = kronn();
    let done = to.import(&archive).await.unwrap();
    assert_eq!(done.artifacts_added, 1);
    let said = done
        .warnings
        .iter()
        .any(|w| w.contains("revision 1 (js/app.js)"));
    assert!(said, "{:?}", done.warnings);
}

/// A workflow saved twice, its line approved by a person.
async fn with_a_workflow() -> Kronn {
    let kronn = kronn();
    kronn
        .run(|conn| {
            let mut workflow: crate::models::Workflow = serde_json::from_value(serde_json::json!({
                "id": "wf", "name": "Nightly", "project_id": null, "trigger": {"type": "Manual"},
                "actions": [], "safety": {}, "workspace_config": null, "concurrency_limit": null,
                "enabled": false, "exec_allowlist": ["aws"], "created_at": "2026-12-01T00:00:00Z",
                "updated_at": "2026-12-01T00:00:00Z",
                "steps": [{"name": "run", "step_type": {"type": "Exec"}, "agent": "ClaudeCode",
                    "prompt_template": "", "mode": {"type": "Normal"}, "exec_command": "aws",
                    "exec_args": ["s3", "ls", "{{previous_step.output}}"],
                    "exec_unmodelled_args_approved": true}]
            }))?;
            crate::db::workflows::insert_workflow(conn, &workflow)?;
            workflow.name = "Nightly v2".into();
            crate::db::workflows::update_workflow(conn, &workflow)?;
            Ok(())
        })
        .await;
    kronn
}

impl Kronn {
    async fn history(&self) -> crate::models::WorkflowHistory {
        self.run(crate::db::workflow_revisions::exported).await
    }
}

fn without_history(bytes: Vec<u8>) -> Option<Vec<u8>> {
    let mut data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    data["version"] = 8.into();
    data.as_object_mut().unwrap().remove("workflow_history");
    Some(serde_json::to_vec(&data).unwrap())
}

#[tokio::test]
async fn the_history_of_a_workflow_comes_back_without_a_second_first_revision() {
    let from = with_a_workflow().await;
    let sent = from.history().await;
    assert_eq!(sent.revisions.len(), 2);
    let text = serde_json::to_string(&sent).unwrap();
    assert!(!text.contains("exec_unmodelled_args_approved"));
    let (archive, _) = from.export().await;

    let to = kronn();
    to.import(&archive).await.unwrap();
    let same = |history: &crate::models::WorkflowHistory| {
        serde_json::to_value((&history.texts, &history.revisions)).unwrap()
    };
    assert_eq!(same(&to.history().await), same(&sent));

    // An older archive has none: what is here stays.
    let older = changed(&archive, "data.json", without_history);
    to.import(&older).await.unwrap();
    assert_eq!(same(&to.history().await), same(&sent));
    let empty = kronn();
    empty.import(&older).await.unwrap();
    assert_eq!(empty.history().await.revisions.len(), 1);
}

#[tokio::test]
async fn a_history_nobody_here_sealed_says_an_agent_wrote_its_lines() {
    let from = with_a_workflow().await;
    let (archive, _) = from.export().await;
    let forged = changed(&archive, "data.json", |bytes| {
        let mut data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        data["workflow_history"]["seal"] = "00".into();
        Some(serde_json::to_vec(&data).unwrap())
    });
    let to = kronn();
    to.import(&forged).await.unwrap();
    let history = to.history().await;
    for revision in history
        .revisions
        .iter()
        .filter(|revision| revision.revision < 3)
    {
        let text = &history.texts[&revision.files["workflow.json"]];
        assert!(text.contains("\"exec_agent_written\": true"), "{text}");
    }

    let empty_place = changed(&archive, "data.json", |bytes| {
        let mut data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        data["workflow_history"]["revisions"][0]["place"] = "".into();
        Some(serde_json::to_vec(&data).unwrap())
    });
    let refused = kronn().import(&empty_place).await.unwrap_err();
    assert!(refused.contains("does not say where"), "{refused}");
}
