use super::*;

fn export() -> serde_json::Value {
    serde_json::json!({"kind": "kronn.workflow", "version": 4, "exported_at": "x",
        "workflow": {"id": "w", "name": "Relève", "steps": [
            {"name": "Lire", "exec_command": "sh", "exec_args": ["-c", "date"]}]}})
}

fn french() -> Kept {
    Kept {
        language: "fr".into(),
        around: crate::core::bundle_readme::Around {
            before: "# À nous\r\n".into(),
            after: "Fin".into(),
        },
    }
}

async fn zip_of(value: &serde_json::Value) -> Vec<u8> {
    let (answer, _) = packed(value.clone(), "workflow", &BTreeMap::new(), &french());
    let headers = answer.headers();
    assert_eq!(headers[header::CONTENT_TYPE], "application/zip");
    let name = headers[header::CONTENT_DISPOSITION].to_str().unwrap();
    assert!(name.contains("releve.zip"), "{name}");
    let body = axum::body::to_bytes(answer.into_body(), usize::MAX).await;
    body.unwrap().to_vec()
}

#[tokio::test]
async fn an_export_zipped_twice_has_the_same_bytes_and_opens_again() {
    let bytes = zip_of(&export()).await;
    assert_eq!(zip_of(&export()).await, bytes);
    let opened = opened(&unzipped(&bytes).unwrap()).unwrap();
    let back: serde_json::Value = serde_json::from_str(&opened).unwrap();
    assert_eq!(back["workflow"]["steps"], export()["workflow"]["steps"]);
    assert_eq!(back["kind"], "kronn.workflow");
}

#[test]
fn a_folder_opens_wherever_it_was_put_and_whatever_a_system_adds() {
    let (_, files) = bundle_folder::pack(export()).unwrap();
    for at in ["", "Downloads/releve/", "a/b/c/d/"] {
        let mut moved: Files = files
            .iter()
            .map(|(path, bytes)| (format!("{at}{path}"), bytes.clone()))
            .collect();
        let mut out = Collected::default();
        moved.insert("__MACOSX/x".into(), vec![0]);
        moved.insert(format!("{at}.DS_Store"), vec![0]);
        for (path, bytes) in moved {
            if let Some(path) = out.accept(&path).unwrap() {
                out.add(path, bytes).unwrap();
            }
        }
        let content = opened(&out.finish().unwrap()).unwrap();
        assert!(content.contains("Relève"), "{at}");
    }
    let (_, two) = bundle_folder::pack(export()).unwrap();
    let both: Files = two
        .iter()
        .flat_map(|(path, bytes)| ["a/", "b/"].map(|at| (format!("{at}{path}"), bytes.clone())))
        .collect();
    assert!(opened(&both)
        .unwrap_err()
        .to_string()
        .contains("a/releve/kronn-workflow.json"));
    assert!(opened(&Files::from([("read.me".to_string(), Vec::new())])).is_err());
}

/// Each of these would be written elsewhere, or over another file, on some system.
#[test]
fn a_zip_that_is_not_plain_files_is_refused_by_name() {
    let options = zip::write::SimpleFileOptions::default();
    for (paths, named) in [
        (vec!["../out.json"], "../out.json"),
        (vec!["/etc/x"], "/etc/x"),
        (vec!["C:/x"], "C:/x"),
        (vec!["a\\..\\x"], "x"),
        (vec!["a/con.json"], "con.json"),
        (vec!["a/é.md", "a/É.md"], "a/É.md"),
        (vec!["a/b", "a/b/c"], "a/b"),
    ] {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for path in paths {
            zip.start_file(path, options).unwrap();
            zip.write_all(b"1").unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        let why = unzipped(&bytes).unwrap_err();
        assert!(why.contains(named), "{why}");
    }
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    zip.add_symlink("a/link", "/etc/passwd", options).unwrap();
    let why = unzipped(&zip.finish().unwrap().into_inner()).unwrap_err();
    assert!(why.contains("a/link"), "{why}");
    assert!(unzipped(b"no zip").is_err());
}

#[test]
fn a_zip_that_swells_is_stopped_at_the_limit() {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    let block = vec![0u8; MAX_BUNDLE_BYTES / 2 + 1];
    for path in ["one.bin", "two.bin"] {
        zip.start_file(path, options).unwrap();
        zip.write_all(&block).unwrap();
    }
    let bytes = zip.finish().unwrap().into_inner();
    assert!(bytes.len() < 1024 * 1024);
    assert!(unzipped(&bytes).unwrap_err().contains("two.bin"));
}

#[test]
fn a_quick_prompt_a_quick_api_and_a_quick_exec_are_folders_too() {
    for (field, object, file) in [
        (
            "quick_prompt",
            serde_json::json!({"id": "q", "name": "Relire", "prompt_template": "Relis"}),
            "relire/prompt.md",
        ),
        (
            "quick_api",
            serde_json::json!({"id": "q", "name": "Relire"}),
            "relire/api.json",
        ),
        (
            "quick_exec",
            serde_json::json!({"id": "q", "name": "Relire", "command": "sh", "args": ["-c", "date"]}),
            "relire/script.sh",
        ),
    ] {
        let export = serde_json::json!({"kind": format!("kronn.{field}"), "version": 1, field: object.clone()});
        let (_, files) = bundle_folder::pack(export).unwrap();
        assert!(files.contains_key(file), "{file}");
        let back = bundle_folder::unpack(&files, bundle_folder::manifests(&files)[0]).unwrap();
        for (name, value) in object.as_object().unwrap() {
            assert_eq!(&back[field][name], value);
        }
    }
}

/// Two copies of one object stay two objects.
#[test]
fn an_object_takes_its_first_id_everywhere_but_never_the_one_of_another() {
    let id = |end: u8| format!("9b2d1f63-3b4d-4e5f-8a9b-0000000000{end}");
    let (a, b, c, origin) = (id(12), id(13), id(14), id(10));
    let mut bundle = serde_json::json!({
        "workflow": {"id": b, "steps": [{"exec_args": [format!("é --run={}", a.to_uppercase()), c]}]},
        "referenced_workflows": [{"id": c}, {"id": a}],
        "referenced_skills": [{"id": "custom-a"}],
    });
    let first = [&a, &c].map(|copy| (copy.clone(), origin.clone()));
    bundle_folder::with_ids(&mut bundle, &first.into());
    let arguments = &bundle["workflow"]["steps"][0]["exec_args"];
    assert_eq!(arguments[0], format!("é --run={origin}"));
    assert_eq!(arguments[1], c);
    assert_eq!(bundle["referenced_workflows"][0]["id"], origin);
    assert_eq!(bundle["referenced_workflows"][1]["id"], c);
}

#[test]
fn an_export_of_a_later_kronn_says_which_one_it_needs() {
    let (root, mut files) = bundle_folder::pack(export()).unwrap();
    let manifest = bundle_folder::manifests(&files)[0].to_string();
    assert!(manifest.starts_with(&root));
    let text = String::from_utf8(files[&manifest].clone()).unwrap();
    assert!(
        text.contains("\"minimum_kronn_version\": \"0.16.0\""),
        "{text}"
    );
    assert!(!opened(&files).unwrap().contains("minimum_kronn_version"));

    let later = text.replace("\"0.16.0\"", "\"99.0.0\"");
    files.insert(manifest.clone(), later.into_bytes());
    let Json(answer) = unopened::<()>(opened(&files).unwrap_err());
    assert_eq!(answer.error_code.as_deref(), Some("export_needs_kronn"));
    assert_eq!(answer.error_params["version"], "99.0.0");

    for odd in [
        "\"soon\"",
        "\"99.0.0-any text\"",
        "\"99.0\"",
        "\"+99.0.0\"",
        "99",
        "{}",
        "null",
    ] {
        let odd = text.replace("\"0.16.0\"", odd);
        files.insert(manifest.clone(), odd.into_bytes());
        let Json(answer) = unopened::<()>(opened(&files).unwrap_err());
        assert_eq!(answer.error_code.as_deref(), Some("export_folder"));
    }
    // What was exported before the field existed still opens.
    let line = "  \"minimum_kronn_version\": \"0.16.0\",\n";
    assert!(text.contains(line), "{text}");
    files.insert(manifest, text.replace(line, "").into_bytes());
    assert!(opened(&files).is_ok());
}

#[tokio::test]
async fn the_readme_says_its_language_and_the_text_of_people_travels_beside_the_content() {
    let files = unzipped(&zip_of(&export()).await).unwrap();
    let text = |name: &str| String::from_utf8(files[&format!("releve/{name}")].clone()).unwrap();
    let readme = text("README.md");
    assert!(readme.starts_with("# À nous\r\n<!-- kronn:begin -->\n# Relève\n"));
    assert!(readme.contains("## Fonctionnement"), "{readme}");
    for (path, bytes) in files.iter().filter(|(path, _)| !path.ends_with(".md")) {
        assert!(!String::from_utf8_lossy(bytes).contains("À nous"), "{path}");
    }
    let content = opened(&files).unwrap();
    assert_eq!(
        crate::core::bundle_readme::carried(&content).unwrap(),
        Some(crate::core::bundle_readme::Carried {
            language: "fr".into(),
            around: Some(french().around),
        })
    );
    // Given to a pack, it is not believed: only what this Kronn kept is written.
    let sent: serde_json::Value = serde_json::from_str(&content).unwrap();
    let other = Kept {
        language: "en".into(),
        around: Default::default(),
    };
    let (_, files) = bundle_folder::pack_with_readme(sent, &other).unwrap();
    assert!(!files
        .values()
        .any(|bytes| String::from_utf8_lossy(bytes).contains("À nous")));
}

#[test]
fn a_readme_in_doubt_is_refused_by_its_path_and_one_without_block_is_kept_whole() {
    let (_, mut files) = bundle_folder::pack(export()).unwrap();
    files.insert("releve/README.md".into(), b"Ours".to_vec());
    let content = opened(&files).unwrap();
    let kept = crate::core::bundle_readme::carried(&content)
        .unwrap()
        .unwrap();
    assert_eq!(kept.around.unwrap().before, "Ours\n");
    files.insert(
        "releve/README.md".into(),
        b"<!-- kronn:begin -->\nlost".to_vec(),
    );
    let refused = opened(&files).unwrap_err().to_string();
    assert!(refused.contains("'releve/README.md'"), "{refused}");
}

#[test]
fn an_export_no_kronn_would_open_is_not_made() {
    assert!(check_opens(MAX_ENTRIES, MAX_BUNDLE_BYTES).is_ok());
    assert!(check_opens(MAX_ENTRIES + 1, 0).is_err());
    assert!(check_opens(1, MAX_BUNDLE_BYTES + 1).is_err());
}

const PROJECT: &str = "p-exchange";

/// A Kronn with one project, `repo` its folder.
async fn kronn(repo: &std::path::Path) -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    let config = crate::core::config::default_config();
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(config));
    let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
    let path = repo.display().to_string();
    let insert = move |conn: &rusqlite::Connection| {
        let sql = "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES (?1, 'P', ?2, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')";
        Ok(conn.execute(sql, [PROJECT, &path])?)
    };
    state.db.with_conn(insert).await.unwrap();
    state
}

async fn export_of(state: &AppState, id: &str) -> Files {
    let exported = crate::api::workflows::export_workflow(
        State(state.clone()),
        axum::extract::Path(id.to_string()),
        None,
        None,
        axum::extract::Query(Default::default()),
    );
    let json = axum::body::to_bytes(exported.await.into_body(), usize::MAX);
    let answer = pack(State(state.clone()), json.await.unwrap()).await;
    assert!(answer.status().is_success());
    let zip = axum::body::to_bytes(answer.into_body(), usize::MAX);
    unzipped(&zip.await.unwrap()).unwrap()
}

/// The files as text, for a failure a person can read.
fn texts(files: &Files) -> BTreeMap<&str, std::borrow::Cow<'_, str>> {
    files
        .iter()
        .map(|(path, bytes)| (path.as_str(), String::from_utf8_lossy(bytes)))
        .collect()
}

fn arriving(
    files: &Files,
    update_copy: Option<crate::models::BundleCopyUpdate>,
) -> crate::models::ImportWorkflowRequest {
    serde_json::from_value(serde_json::json!({
        "content": opened(files).unwrap(), "project_id": PROJECT, "update_copy": update_copy
    }))
    .unwrap()
}

/// An update sends back the copy it was shown, unless `request` already holds one.
async fn import(
    state: &AppState,
    mut request: crate::models::ImportWorkflowRequest,
) -> Result<crate::models::Workflow, String> {
    if request.update_copy.is_some() && request.update_seen.is_none() {
        let preview = crate::api::workflows::import_workflow_preview(
            State(state.clone()),
            Json(request.clone()),
        );
        let preview = preview.await.0.data.unwrap();
        request.update_seen = preview.existing_copy.map(|copy| copy.seen);
    }
    let answer =
        crate::api::workflows::import_workflow(State(state.clone()), None, None, Json(request));
    let answer = answer.await.0;
    answer.data.ok_or(answer.error.unwrap_or_default())
}

async fn known(state: &AppState, files: &Files) -> Option<crate::models::ImportCopy> {
    let request = Json(arriving(files, None));
    let preview = crate::api::workflows::import_workflow_preview(State(state.clone()), request);
    preview.await.0.data.unwrap().existing_copy
}

async fn change(
    state: &AppState,
    id: &str,
    edit: impl FnOnce(&mut crate::models::Workflow) + Send + 'static,
) {
    let id = id.to_string();
    let save = move |conn: &rusqlite::Connection| {
        let mut workflow = crate::db::workflows::get_workflow(conn, &id)?.unwrap();
        edit(&mut workflow);
        crate::db::workflows::update_workflow(conn, &workflow)
    };
    state.db.with_conn(save).await.unwrap();
}

async fn count(state: &AppState) -> usize {
    let list = |conn: &rusqlite::Connection| crate::db::workflows::list_workflows(conn);
    state.db.with_conn(list).await.unwrap().len()
}

async fn origin(repo: &std::path::Path) -> AppState {
    let state = kronn(repo).await;
    let workflow: crate::models::Workflow = serde_json::from_value(serde_json::json!({
        "id": "wf-origin", "name": "Nightly", "project_id": PROJECT,
        "trigger": {"type": "Manual"}, "actions": [], "safety": {}, "workspace_config": null,
        "concurrency_limit": null, "enabled": false, "exec_allowlist": ["python3", "sh"],
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        "steps": [
            {"name": "read", "step_type": {"type": "Exec"}, "agent": "ClaudeCode",
             "prompt_template": "", "mode": {"type": "Normal"}, "exec_command": "python3",
             "exec_args": ["-u", "-c", "print(1)\nprint(2)\n"]},
            {"name": "write", "step_type": {"type": "Exec"}, "agent": "ClaudeCode",
             "prompt_template": "", "mode": {"type": "Normal"}, "exec_command": "sh",
             "exec_args": ["-c", "date"]}]}))
    .unwrap();
    let insert =
        move |conn: &rusqlite::Connection| crate::db::workflows::insert_workflow(conn, &workflow);
    state.db.with_conn(insert).await.unwrap();
    state
}

/// A to B and back: one workflow on each side, whatever its name and its folder become.
#[tokio::test]
async fn a_workflow_that_travels_updates_the_same_copy_on_both_sides() {
    use crate::models::BundleCopyUpdate::{IfUnchanged, Overwrite};
    use crate::models::ProjectRepositoryResourceStatus as Status;
    let repo = tempfile::tempdir().unwrap();
    let (a, b) = (origin(repo.path()).await, kronn(repo.path()).await);
    let sent = export_of(&a, "wf-origin").await;
    assert!(known(&b, &sent).await.is_none());
    let copy = import(&b, arriving(&sent, None)).await.unwrap().id;
    assert_eq!(
        export_of(&b, &copy).await,
        sent,
        "an untouched copy gives the same files"
    );
    assert_eq!(known(&b, &sent).await.unwrap().status, Status::UpToDate);

    // B renames it and changes one script; A finds its own workflow again.
    change(&b, &copy, |workflow| {
        workflow.name = "Every night".into();
        workflow.steps[1].exec_args = vec!["-c".into(), "uptime".into()];
    })
    .await;
    let back = export_of(&b, &copy).await;
    assert!(back.keys().all(|path| path.starts_with("every-night/")));
    let found = known(&a, &back).await.unwrap();
    assert_eq!(found.id, "wf-origin");
    assert_eq!(found.status, Status::RepositoryNewer);
    assert!(!found.to_confirm);
    change(&a, "wf-origin", |workflow| {
        workflow.steps[0].exec_unmodelled_args_approved = Some(true);
        workflow.steps[1].exec_unmodelled_args_approved = Some(true);
    })
    .await;
    let moved: Files = back
        .iter()
        .map(|(path, bytes)| (format!("moved/elsewhere/{path}"), bytes.clone()))
        .collect();
    let updated = import(&a, arriving(&moved, Some(IfUnchanged)))
        .await
        .unwrap();
    assert_eq!(
        (updated.id.as_str(), updated.name.as_str()),
        ("wf-origin", "Every night")
    );
    let approved = |at: usize| updated.steps[at].exec_unmodelled_args_approved;
    assert_eq!(
        approved(0),
        Some(true),
        "an unchanged script keeps its approval"
    );
    assert_eq!(approved(1), None, "a changed one asks again");
    assert_eq!((count(&a).await, count(&b).await), (1, 1));
    assert_eq!(texts(&export_of(&a, "wf-origin").await), texts(&back));

    // Changed on both sides: nothing is replaced without a confirmation.
    change(&a, "wf-origin", |workflow| workflow.name = "Ours".into()).await;
    change(&b, &copy, |workflow| workflow.name = "Theirs".into()).await;
    let theirs = export_of(&b, &copy).await;
    let found = known(&a, &theirs).await.unwrap();
    assert!(found.status == Status::Conflict && found.to_confirm);
    let refused = import(&a, arriving(&theirs, Some(IfUnchanged))).await;
    assert!(refused.unwrap_err().contains("confirm to replace it"));
    let replaced = import(&a, arriving(&theirs, Some(Overwrite)))
        .await
        .unwrap();
    assert_eq!(
        (replaced.id.as_str(), replaced.name.as_str()),
        ("wf-origin", "Theirs")
    );
    assert_eq!(known(&a, &theirs).await.unwrap().status, Status::UpToDate);
}

/// Three times each way between a Kronn in French and one in English: the same bytes.
#[tokio::test]
async fn the_language_of_an_instance_changes_no_file() {
    use crate::models::BundleCopyUpdate::IfUnchanged;
    let repo = tempfile::tempdir().unwrap();
    let (a, b) = (origin(repo.path()).await, kronn(repo.path()).await);
    a.config.write().await.ui_language = "fr".into();
    b.config.write().await.ui_language = "en".into();
    let sent = export_of(&a, "wf-origin").await;
    let readme = String::from_utf8_lossy(&sent["nightly/README.md"]).into_owned();
    assert!(readme.contains("Contenu"), "{readme}");
    let copy = import(&b, arriving(&sent, None)).await.unwrap().id;
    for _ in 0..3 {
        let back = export_of(&b, &copy).await;
        assert_eq!(texts(&back), texts(&sent));
        import(&a, arriving(&back, Some(IfUnchanged)))
            .await
            .unwrap();
        let again = export_of(&a, "wf-origin").await;
        assert_eq!(texts(&again), texts(&sent));
        import(&b, arriving(&again, Some(IfUnchanged)))
            .await
            .unwrap();
    }
}

/// A checkout that writes CRLF changes nothing.
#[tokio::test]
async fn line_endings_are_no_change_and_ask_for_no_approval() {
    use crate::models::BundleCopyUpdate::IfUnchanged;
    let repo = tempfile::tempdir().unwrap();
    let (a, b) = (origin(repo.path()).await, kronn(repo.path()).await);
    let sent = export_of(&a, "wf-origin").await;
    let copy = import(&b, arriving(&sent, None)).await.unwrap().id;
    let approve = |workflow: &mut crate::models::Workflow| {
        workflow.steps[0].exec_unmodelled_args_approved = Some(true);
    };
    change(&b, &copy, approve).await;
    let crlf: Files = sent
        .iter()
        .map(|(path, bytes)| {
            let text = String::from_utf8(bytes.clone()).unwrap();
            (path.clone(), text.replace('\n', "\r\n").into_bytes())
        })
        .collect();
    let found = known(&b, &crlf).await.unwrap();
    assert_eq!(
        found.status,
        crate::models::ProjectRepositoryResourceStatus::UpToDate
    );
    let updated = import(&b, arriving(&crlf, Some(IfUnchanged)))
        .await
        .unwrap();
    assert_eq!(updated.id, copy);
    assert_eq!(updated.steps[0].exec_unmodelled_args_approved, Some(true));
}

/// A copy made here is another workflow, and one of another project is not this one.
#[tokio::test]
async fn a_duplicate_and_a_copy_of_another_project_are_not_the_workflow() {
    let repo = tempfile::tempdir().unwrap();
    let a = origin(repo.path()).await;
    let sent = export_of(&a, "wf-origin").await;
    let mut clone = arriving(&sent, None);
    clone.keep_pasted = Some(true);
    let clone = import(&a, clone).await.unwrap().id;
    let of_clone = export_of(&a, &clone).await;
    assert_eq!(known(&a, &of_clone).await.unwrap().id, clone);
    assert_eq!(known(&a, &sent).await.unwrap().id, "wf-origin");

    change(&a, "wf-origin", |workflow| workflow.project_id = None).await;
    assert!(known(&a, &sent).await.is_none());
}

/// A change saved between the export and the file made of it is not in the file.
#[tokio::test]
async fn a_change_saved_while_a_file_is_made_is_still_a_change() {
    let repo = tempfile::tempdir().unwrap();
    let a = origin(repo.path()).await;
    let exported = crate::api::workflows::export_workflow(
        State(a.clone()),
        axum::extract::Path("wf-origin".into()),
        None,
        None,
        axum::extract::Query(Default::default()),
    );
    let json = axum::body::to_bytes(exported.await.into_body(), usize::MAX);
    let json = json.await.unwrap();
    change(&a, "wf-origin", |workflow| workflow.name = "Later".into()).await;
    let zip = pack(State(a.clone()), json).await;
    let zip = axum::body::to_bytes(zip.into_body(), usize::MAX);
    let sent = unzipped(&zip.await.unwrap()).unwrap();
    let found = known(&a, &sent).await.unwrap();
    assert!(found.to_confirm, "{found:?}");
    assert_eq!(
        found.status,
        crate::models::ProjectRepositoryResourceStatus::KronnNewer
    );
}

/// What was confirmed is what was shown: not another copy, nor a later state of it.
#[tokio::test]
async fn an_update_confirmed_for_something_else_is_refused() {
    use crate::models::BundleCopyUpdate::Overwrite;
    let repo = tempfile::tempdir().unwrap();
    let (a, b) = (origin(repo.path()).await, kronn(repo.path()).await);
    let sent = export_of(&a, "wf-origin").await;
    let first = import(&b, arriving(&sent, None)).await.unwrap().id;
    let second = import(&b, arriving(&sent, None)).await.unwrap().id;
    let shown = known(&b, &sent).await.unwrap();
    assert_eq!(shown.id, second);
    let mut request = arriving(&sent, Some(Overwrite));
    request.update_seen = Some(shown.seen);
    // The other one becomes the last exchanged.
    export_of(&b, &first).await;
    assert_eq!(known(&b, &sent).await.unwrap().id, first);
    let refused = import(&b, request.clone()).await.unwrap_err();
    assert!(refused.contains("since it was shown"), "{refused}");

    request.update_seen = Some(known(&b, &sent).await.unwrap().seen);
    change(&b, &first, |workflow| workflow.name = "Meanwhile".into()).await;
    let refused = import(&b, request).await.unwrap_err();
    assert!(refused.contains("since it was shown"), "{refused}");
    let mut blind = arriving(&sent, Some(Overwrite));
    blind.update_seen = Some(String::new());
    assert!(import(&b, blind).await.is_err());
}

/// Only what this Kronn decided of a step goes, never a value a person wrote under that name.
#[tokio::test]
async fn an_export_drops_approvals_and_no_data() {
    let repo = tempfile::tempdir().unwrap();
    let a = origin(repo.path()).await;
    change(&a, "wf-origin", |workflow| {
        let mut step = workflow.steps[1].clone();
        step.name = "repair".into();
        step.exec_unmodelled_args_approved = Some(true);
        step.exec_agent_lines = vec!["sh -c date".into()];
        workflow.on_failure = vec![step];
        workflow.steps[0].json_data_payload =
            Some(serde_json::json!({"exec_agent_written": "kept"}));
    })
    .await;
    let sent = export_of(&a, "wf-origin").await;
    let all: String = texts(&sent).values().map(|text| text.as_ref()).collect();
    assert!(all.contains("\"exec_agent_written\": \"kept\""));
    assert!(!all.contains("exec_unmodelled_args_approved") && !all.contains("exec_agent_lines"));
    change(&a, "wf-origin", |workflow| {
        workflow.on_failure[0].exec_unmodelled_args_approved = None;
    })
    .await;
    let found = known(&a, &sent).await.unwrap();
    assert!(!found.to_confirm, "approving is no change: {found:?}");
}

/// An Artifact with a button, the workflow it runs, and a Quick Exec that workflow reads.
fn artifact_export(text: &str, command: &str, with_exec: bool) -> String {
    let dates = ("2026-01-01T00:00:00Z", "2026-01-01T00:00:00Z");
    let mut steps = vec![serde_json::json!({
        "name": "run", "step_type": {"type": "Exec"}, "agent": "ClaudeCode", "prompt_template": "",
        "mode": {"type": "Normal"}, "exec_command": "python3", "exec_args": ["-c", command]})];
    let mut execs = Vec::new();
    if with_exec {
        steps.push(serde_json::json!({
            "name": "collect", "step_type": {"type": "CollectApiData"}, "agent": "ClaudeCode",
            "prompt_template": "", "mode": {"type": "Normal"},
            "collect_api_data": {"sources": [{"alias": "disk", "quick_exec_id": "qe-origin"}]}}));
        execs.push(serde_json::json!({
            "id": "qe-origin", "name": "Disk", "icon": "💽", "description": "", "command": "df",
            "args": ["-h"], "timeout_secs": 30, "output_format": "text", "variables": [],
            "project_id": null, "pinned": false, "created_at": dates.0, "updated_at": dates.1}));
    }
    serde_json::json!({
        "kind": "kronn.artifact", "version": 3, "exported_at": dates.0,
        "artifact": {"id": "page-origin", "title": "Board", "slug": "board",
            "html": format!("<!doctype html><html><body><h1>{text}</h1></body></html>"),
            "created_by_agent": null, "datasets": [{"name": "score", "kind": "snapshot",
                "has_current": false, "current": null, "schema": null, "max_points": 100,
                "max_age_days": null, "updated_at": dates.0, "points": []}]},
        "referenced_workflows": [{
            "id": "wf-beside", "name": "Refresh", "project_id": null, "trigger": {"type": "Manual"},
            "actions": [], "safety": {}, "workspace_config": null, "concurrency_limit": null,
            "enabled": false, "exec_allowlist": ["python3", "df"], "steps": steps,
            "created_at": dates.0, "updated_at": dates.1}],
        "referenced_quick_execs": execs})
    .to_string()
}

async fn artifact(
    state: &AppState,
    content: &str,
    update: Option<crate::models::BundleCopyUpdate>,
) -> Result<
    (
        crate::models::ArtifactImportPreview,
        crate::models::ArtifactImportResult,
    ),
    String,
> {
    use crate::api::artifact_portability::{import, preview};
    let mut request: crate::models::ArtifactImportRequest = serde_json::from_value(
        serde_json::json!({"content": content, "project_id": PROJECT, "update_copy": update,
            "approved_quick_exec_ids": content.contains("qe-origin").then_some("qe-origin").iter().collect::<Vec<_>>()}),
    )
    .unwrap();
    let shown = preview(State(state.clone()), Json(request.clone())).await;
    let shown = shown.0.data.ok_or(shown.0.error.unwrap_or_default())?;
    request.preview_digest = Some(shown.digest.clone());
    request.update_seen = shown.existing_copy.as_ref().map(|copy| copy.seen.clone());
    let done = import(State(state.clone()), None, None, Json(request)).await;
    let done = done.0.data.ok_or(done.0.error.unwrap_or_default())?;
    Ok((shown, done))
}

/// #953 — the page, its workflow and its Quick Exec are rewritten where they are.
#[tokio::test]
#[serial_test::serial]
async fn an_artifact_export_updates_the_copies_it_made() {
    use crate::models::BundleCopyUpdate::{IfUnchanged, Overwrite};
    let data = tempfile::tempdir().unwrap();
    crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    let repo = tempfile::tempdir().unwrap();
    let state = kronn(repo.path()).await;
    let first = artifact_export("One", "print(1)", true);
    let page = artifact(&state, &first, None).await.unwrap().1.artifact;
    let list = |conn: &rusqlite::Connection| crate::db::workflows::list_workflows(conn);
    let beside = state.db.with_conn(list).await.unwrap().remove(0);
    let exec = beside.steps[1].collect_api_data.as_ref().unwrap().sources[0]
        .quick_exec_id
        .clone();
    let (workflow, quick, board) = (beside.id.clone(), exec.clone(), page.id.clone());
    let reviewed = move |conn: &rusqlite::Connection| {
        let mut saved = crate::db::workflows::get_workflow(conn, &workflow)?.expect("workflow");
        saved.enabled = true;
        saved.pinned = true;
        saved.steps[0].exec_unmodelled_args_approved = Some(true);
        crate::db::workflows::update_workflow(conn, &saved)?;
        let mut exec = crate::db::quick_execs::get_quick_exec(conn, &quick)?.expect("quick exec");
        exec.unmodelled_args_approved = Some(true);
        crate::db::quick_execs::update_quick_exec(conn, &exec)?;
        let sql = "UPDATE live_page_datasets SET current_json = '7' WHERE page_id = ?1";
        Ok(conn.execute(sql, [&board])?)
    };
    assert_eq!(state.db.with_conn(reviewed).await.unwrap(), 1);

    // Only the page moved: everything else stays as it was, enabled and approved.
    let second = artifact_export("Two", "print(1)", true);
    let (shown, done) = artifact(&state, &second, Some(IfUnchanged)).await.unwrap();
    let copy = shown.existing_copy.unwrap();
    assert!(!copy.to_confirm && copy.dropped.is_empty(), "{copy:?}");
    assert_eq!(done.artifact.id, page.id);
    assert_ne!(done.artifact.current_revision_id, page.current_revision_id);
    assert!(done.disabled.is_empty(), "{:?}", done.disabled);
    let board = page.id.clone();
    let value = move |conn: &rusqlite::Connection| {
        let sql = "SELECT current_json FROM live_page_datasets WHERE page_id = ?1";
        Ok(conn.query_row(sql, [&board], |row| row.get::<_, String>(0))?)
    };
    assert_eq!(state.db.with_conn(value).await.unwrap(), "7");
    let now = state.db.with_conn(list).await.unwrap();
    assert_eq!((now.len(), &now[0].id), (1, &beside.id));
    assert!(now[0].enabled && now[0].pinned);
    assert_eq!(now[0].steps[0].exec_unmodelled_args_approved, Some(true));

    // A changed script waits for a person; the Quick Exec the export drops stays.
    // So does a workflow of this Kronn that still runs what the file drops.
    let (mut ours, called) = (now[0].clone(), exec.clone());
    (ours.id, ours.name) = ("wf-ours".into(), "Ours too".into());
    ours.steps.remove(0);
    let ours = move |conn: &rusqlite::Connection| {
        assert!(
            ours.steps[0]
                .collect_api_data
                .as_ref()
                .expect("a source")
                .sources[0]
                .quick_exec_id
                == called
        );
        crate::db::workflows::insert_workflow(conn, &ours)
    };
    state.db.with_conn(ours).await.unwrap();
    // Left out of a file by a choice, it is not dropped.
    let partial = artifact_export("Two", "print(1)", false).replacen(
        '{',
        r#"{"cited": [{"id": "qe-origin", "included": false}],"#,
        1,
    );
    let content = partial.clone();
    let root = page.id.clone();
    let gone = move |conn: &rusqlite::Connection| {
        let bundle = serde_json::from_str(&content)?;
        crate::db::bundle_children::dropped(conn, &root, &bundle, Some(PROJECT))
    };
    assert!(state.db.with_conn(gone).await.unwrap().is_empty());
    let third = artifact_export("Two", "print(2)", false);
    let (shown, done) = artifact(&state, &third, Some(IfUnchanged)).await.unwrap();
    assert_eq!(shown.existing_copy.unwrap().dropped[0].id, exec);
    assert_eq!(done.dropped[0].name, "Disk");
    assert_eq!(done.disabled, ["Ours too", "Refresh"]);
    let now = state.db.with_conn(list).await.unwrap();
    let now = now.into_iter().find(|w| w.id == beside.id).unwrap();
    assert!(!now.enabled);
    assert_eq!(now.steps[0].exec_unmodelled_args_approved, None);

    // The review compares with the version that ran.
    let id = beside.id.clone();
    let review =
        move |conn: &rusqlite::Connection| crate::api::workflow_changes::changes_of(conn, &id);
    let review = state.db.with_conn(review).await.unwrap().unwrap();
    let steps = &review.resources[0].changes;
    assert!(
        steps.iter().any(|change| change
            .before
            .as_deref()
            .is_some_and(|was| was.contains("print(1)"))),
        "{steps:?}"
    );

    // Told once. Changed here since: nothing is replaced without a confirmation.
    change(&state, &beside.id, |workflow| workflow.name = "Ours".into()).await;
    let fourth = artifact_export("Three", "print(2)", false);
    let refused = artifact(&state, &fourth, Some(IfUnchanged)).await;
    assert!(refused.unwrap_err().contains("confirm to replace it"));
    let (shown, _) = artifact(&state, &fourth, Some(Overwrite)).await.unwrap();
    let copy = shown.existing_copy.unwrap();
    assert!(copy.dropped.is_empty());
    assert_eq!(copy.changed_children, ["Ours"]);
    assert_eq!(count(&state).await, 2);
}

/// KT-1820 — imported beside one of the same name, a copy takes the free name the preview gives,
/// and an update of it keeps that name.
#[tokio::test]
#[serial_test::serial]
async fn a_second_copy_takes_a_free_name_and_keeps_it() {
    use crate::models::BundleCopyUpdate::IfUnchanged;
    let data = tempfile::tempdir().unwrap();
    crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    let repo = tempfile::tempdir().unwrap();
    let state = kronn(repo.path()).await;
    let first = artifact_export("One", "print(1)", false);
    let one = artifact(&state, &first, None).await.unwrap().1.artifact;
    let (shown, done) = artifact(&state, &first, None).await.unwrap();
    assert_eq!(
        shown.entries[0].suggested_name.as_deref(),
        Some("Board (2)")
    );
    assert_eq!(
        (one.title.as_str(), done.artifact.title.as_str()),
        ("Board", "Board (2)")
    );

    let second = artifact_export("Two", "print(1)", false);
    let (shown, updated) = artifact(&state, &second, Some(IfUnchanged)).await.unwrap();
    let copy = shown.existing_copy.unwrap();
    assert!(!copy.to_confirm, "{copy:?}");
    assert_eq!(
        (&updated.artifact.id, updated.artifact.title),
        (&copy.id, copy.name)
    );
}

/// A definition of the data is part of the Artifact; a value it holds is not.
#[tokio::test]
#[serial_test::serial]
async fn an_artifact_whose_data_is_declared_otherwise_has_changed() {
    use crate::models::BundleCopyUpdate::{IfUnchanged, Overwrite};
    let data = tempfile::tempdir().unwrap();
    crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    let repo = tempfile::tempdir().unwrap();
    let state = kronn(repo.path()).await;
    let first = artifact_export("One", "print(1)", false);
    artifact(&state, &first, None).await.unwrap();
    let run = |sql: &'static str| {
        let db = state.db.clone();
        async move { db.with_conn(move |conn| Ok(conn.execute(sql, [])?)).await }
    };
    let second = artifact_export("Two", "print(1)", false);
    run("UPDATE live_page_datasets SET current_json = '9'")
        .await
        .unwrap();
    let (shown, _) = artifact(&state, &second, Some(IfUnchanged)).await.unwrap();
    assert!(!shown.existing_copy.unwrap().to_confirm);

    run("UPDATE live_page_datasets SET max_age_days = 3")
        .await
        .unwrap();
    let third = artifact_export("Three", "print(1)", false);
    let refused = artifact(&state, &third, Some(IfUnchanged)).await;
    assert!(refused.unwrap_err().contains("confirm to replace it"));
    artifact(&state, &third, Some(Overwrite)).await.unwrap();

    // A record made before definitions counted stays one of the same copy.
    use crate::db::repository_bundles::moved;
    assert!(!moved("html", "html+data") && !moved("html+data", "html+data"));
    assert!(moved("html+before", "html+data") && moved("other", "html+data"));

    // A dataset of another kind: nothing at all is written.
    run("UPDATE live_page_datasets SET kind = 'collection'")
        .await
        .unwrap();
    let fourth = artifact_export("Four", "print(4)", false);
    assert!(artifact(&state, &fourth, Some(Overwrite)).await.is_err());
    let bundle: serde_json::Value = serde_json::from_str(&fourth).unwrap();
    let bundle = serde_json::json!({"referenced_artifacts": [bundle["artifact"]]});
    let check = move |conn: &rusqlite::Connection| {
        use crate::db::{bundle_children, resource_identities::CopyKind};
        let page: String = conn.query_row("SELECT id FROM live_pages", [], |row| row.get(0))?;
        bundle_children::record(conn, "root", CopyKind::Page, "page-origin", &page, true)?;
        let targets = bundle_children::targets(conn, "root", &bundle, Some(PROJECT))?;
        assert_eq!(targets.len(), 1);
        Ok(crate::api::copy_update::check_data(conn, &bundle, &targets).is_err())
    };
    assert!(state.db.with_conn(check).await.unwrap());
}

/// KT-1820 — replacing is about the values the person was shown: those published since stay.
#[tokio::test]
#[serial_test::serial]
async fn a_replacement_never_takes_values_nobody_saw() {
    let data = tempfile::tempdir().unwrap();
    crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    let repo = tempfile::tempdir().unwrap();
    let state = kronn(repo.path()).await;
    let first = artifact_export("One", "print(1)", false);
    artifact(&state, &first, None).await.unwrap();
    let set = |value: &'static str| {
        let sql = "UPDATE live_page_datasets SET current_json = ?1";
        let set = move |conn: &rusqlite::Connection| Ok(conn.execute(sql, [value])?);
        state.db.with_conn(set)
    };
    let mut file: serde_json::Value = serde_json::from_str(&first).unwrap();
    let dataset = &mut file["artifact"]["datasets"][0];
    dataset["has_current"] = true.into();
    dataset["current"] = 7.into();
    let name = dataset["name"].as_str().unwrap().to_owned();
    let page = file["artifact"]["id"].as_str().unwrap().to_owned();
    let bundle = file.clone();
    let write = |seen: Option<String>| {
        let choice = crate::models::DataImportChoice {
            page_id: page.clone(),
            dataset: name.clone(),
            action: crate::models::DataImportAction::Replace,
            key: None,
            seen,
        };
        let values = crate::db::data_import::Values {
            current: Some(7.into()),
            points: Vec::new(),
        };
        let write = move |conn: &rusqlite::Connection| {
            let id: String = conn.query_row("SELECT id FROM live_pages", [], |row| row.get(0))?;
            crate::db::data_import::write(conn, &id, &choice.dataset, &values, Some(&choice))
        };
        state.db.with_conn(write)
    };
    set("1").await.unwrap();
    let offered = move |conn: &rusqlite::Connection| {
        let id: String = conn.query_row("SELECT id FROM live_pages", [], |row| row.get(0))?;
        let source = bundle["artifact"]["id"].as_str().unwrap_or_default();
        let targets = [(source.to_owned(), id)].into();
        crate::db::data_import::offered(conn, &bundle, &targets)
    };
    let seen = state.db.with_conn(offered).await.unwrap().remove(0).seen;
    set("2").await.unwrap();
    for refused in [Some(seen.clone()), None] {
        let error = write(refused).await.unwrap_err().to_string();
        assert!(error.contains("changed since the review"), "{error}");
    }
    // Emptied since: still not what was shown.
    let empty = |conn: &rusqlite::Connection| {
        Ok(conn.execute("UPDATE live_page_datasets SET current_json = NULL", [])?)
    };
    state.db.with_conn(empty).await.unwrap();
    assert!(write(Some(seen.clone())).await.is_err());
    set("1").await.unwrap();
    write(Some(seen)).await.unwrap();
    let held = |conn: &rusqlite::Connection| {
        let sql = "SELECT current_json FROM live_page_datasets";
        Ok(conn.query_row(sql, [], |row| row.get::<_, String>(0))?)
    };
    assert_eq!(state.db.with_conn(held).await.unwrap(), "7");
}

/// A resource that was already here is another Artifact's too: no update goes through it.
#[tokio::test]
#[serial_test::serial]
async fn an_update_leaves_what_the_import_only_reused() {
    let data = tempfile::tempdir().unwrap();
    crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    let repo = tempfile::tempdir().unwrap();
    let state = kronn(repo.path()).await;
    let first = artifact_export("One", "print(1)", true);
    artifact(&state, &first, None).await.unwrap();
    let forget = |conn: &rusqlite::Connection| {
        conn.execute("UPDATE quick_execs SET id = 'qe-origin'", [])?;
        Ok(conn.execute("DELETE FROM bundle_children", [])?)
    };
    state.db.with_conn(forget).await.unwrap();
    let second = artifact_export("Two", "print(1)", true).replace("\"-h\"", "\"-k\"");
    let update = Some(crate::models::BundleCopyUpdate::Overwrite);
    // Two resources under one id: the person says which one the page uses.
    assert!(artifact(&state, &second, update).await.is_err());
    let args = |conn: &rusqlite::Connection| {
        Ok(crate::db::quick_execs::get_quick_exec(conn, "qe-origin")?.map(|exec| exec.args))
    };
    let args = state.db.with_conn(args).await.unwrap();
    assert_eq!(args.unwrap(), ["-h"]);
}

/// What is recorded is what was read, and a resource left out of one file is still the root's.
#[tokio::test]
#[serial_test::serial]
async fn an_export_records_what_it_read_and_keeps_what_it_left_out() {
    use crate::db::{bundle_children as children, resource_identities::CopyKind};
    let data = tempfile::tempdir().unwrap();
    crate::core::child_env::set_var("KRONN_DATA_DIR", data.path());
    let repo = tempfile::tempdir().unwrap();
    let state = kronn(repo.path()).await;
    let first = artifact_export("One", "print(1)", true);
    let page = artifact(&state, &first, None).await.unwrap().1.artifact.id;
    let check = move |conn: &rusqlite::Connection| {
        let row = |kind: &str| {
            let sql = "SELECT source_id, target_id, created, fingerprint FROM bundle_children
                       WHERE root_id = ?1 AND kind = ?2";
            conn.query_row(sql, [page.as_str(), kind], |row| {
                let text = |at: usize| row.get::<_, String>(at);
                Ok((text(0)?, text(1)?, row.get::<_, i64>(2)?, text(3)?))
            })
        };
        let (source, workflow, ..) = row("workflow")?;
        let (_, exec, made, _) = row("quick_exec")?;
        let held = [(CopyKind::Workflow, workflow.clone())];
        let read = children::as_read(conn, &held)?;
        conn.execute("UPDATE workflows SET name = 'Later'", [])?;
        let first = [(workflow.clone(), source)].into();
        let mut bundle = serde_json::json!({
            "referenced_workflows": [{"id": workflow}],
            "cited": [{"id": exec, "included": false}]});
        children::record_export(conn, &page, &children::exported(&bundle, &first, &read))?;
        assert_eq!(row("workflow")?.3, read[0].2);
        assert_ne!(children::as_read(conn, &held)?[0].2, read[0].2);
        assert_eq!(row("quick_exec")?.2, made);
        bundle["cited"] = serde_json::json!([]);
        children::record_export(conn, &page, &children::exported(&bundle, &first, &read))?;
        assert_ne!(row("quick_exec")?.2, made);
        Ok(())
    };
    state.db.with_conn(check).await.unwrap();
}

/// Two updates before a person looks: the review shows both, and the fixed command that changed
/// runs nowhere meanwhile.
#[tokio::test]
async fn a_second_update_joins_the_review_of_the_first() {
    use crate::models::BundleCopyUpdate::IfUnchanged;
    let repo = tempfile::tempdir().unwrap();
    let (a, b) = (origin(repo.path()).await, kronn(repo.path()).await);
    let exec: crate::models::QuickExec = serde_json::from_value(serde_json::json!({
        "id": "qe-date", "name": "Date", "icon": "", "description": "", "command": "date", "args": ["-u"], "timeout_secs": 30, "output_format": "text",
        "project_id": PROJECT,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"}))
    .unwrap();
    a.db.with_conn(move |conn| crate::db::quick_execs::insert_quick_exec(conn, &exec))
        .await
        .unwrap();
    change(&a, "wf-origin", |workflow| {
        let step = serde_json::json!({"name": "day", "step_type": {"type": "CollectApiData"},
            "agent": "ClaudeCode", "prompt_template": "", "mode": {"type": "Normal"},
            "collect_api_data": {"sources": [{"alias": "day", "quick_exec_id": "qe-date"}]}});
        workflow.steps.push(serde_json::from_value(step).unwrap());
    })
    .await;
    let copy = import(&b, arriving(&export_of(&a, "wf-origin").await, None))
        .await
        .unwrap()
        .id;
    change(&b, &copy, |workflow| workflow.enabled = true).await;

    change(&a, "wf-origin", |workflow| {
        workflow.steps[1].exec_args = vec!["-c".into(), "uptime".into()];
    })
    .await;
    let first = export_of(&a, "wf-origin").await;
    import(&b, arriving(&first, Some(IfUnchanged)))
        .await
        .unwrap();
    a.db.with_conn(|conn| {
        let mut exec =
            crate::db::quick_execs::get_quick_exec(conn, "qe-date")?.expect("the action");
        exec.args = vec!["-R".into()];
        crate::db::quick_execs::update_quick_exec(conn, &exec)
    })
    .await
    .unwrap();
    let second = export_of(&a, "wf-origin").await;
    import(&b, arriving(&second, Some(IfUnchanged)))
        .await
        .unwrap();

    let id = copy.clone();
    let (kept, exec) =
        b.db.with_conn(move |conn| {
            let exec = crate::db::quick_execs::list_quick_execs(conn)?.remove(0);
            Ok((crate::db::workflow_edits::list(conn, &id)?, exec))
        })
        .await
        .unwrap();
    let kinds: Vec<_> = kept.iter().map(|edit| edit.kind.as_str()).collect();
    assert_eq!(kinds, ["workflow", "qe"]);
    assert_eq!(kept[0].before["steps"][1]["exec_args"][1], "date");
    assert_eq!(kept[1].before["args"], serde_json::json!(["-u"]));
    assert_eq!(exec.args, ["-R"]);
    assert!(crate::core::inline_code::saved_quick_exec_waiting(&exec).is_some());
    let forgotten =
        b.db.with_conn(move |conn| {
            crate::db::workflows::clear_auto_disabled(conn, &copy)?;
            crate::db::workflow_edits::kept(conn, &copy)
        })
        .await
        .unwrap();
    assert!(!forgotten);
}

/// KT-2523 — a page leaves with the file of the library it shows, opens without Kronn, and
/// another Kronn keeps the file in its own library.
#[tokio::test]
#[serial_test::serial]
async fn a_page_travels_with_the_files_of_the_library_it_shows() {
    use crate::core::asset_store::{self, Received};
    use crate::db::assets::{self, NewAsset, Origin};
    let (here, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let repo = tempfile::tempdir().unwrap();
    crate::core::child_env::set_var("KRONN_DATA_DIR", here.path());
    let state = kronn(repo.path()).await;
    let add = |project: Option<&str>, bytes: &'static [u8]| {
        let project_id = project.map(str::to_owned);
        move |conn: &rusqlite::Connection| {
            let limits = Default::default();
            let received = Received::from_reader(&asset_store::root()?, limits, &mut &bytes[..])?;
            let new = NewAsset {
                project_id,
                name: "Wall.svg".into(),
                declared_type: Some("image/svg+xml".into()),
                tags: Vec::new(),
                creator: "user".into(),
                origin: Origin::new(crate::models::AssetSourceKind::Upload, ""),
            };
            Ok(assets::add(conn, &received, &new, chrono::Utc::now())?
                .asset
                .id)
        }
    };
    let image = b"<svg xmlns='http://www.w3.org/2000/svg'><path id='a'/></svg>";
    let shown = state.db.with_conn(add(Some(PROJECT), image)).await.unwrap();
    // One of another project is never in the export, whatever the page names.
    let sql = "INSERT INTO projects (id, name, path, created_at, updated_at)
        VALUES ('p-other', 'O', '/o', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')";
    let insert = move |conn: &rusqlite::Connection| Ok(conn.execute(sql, [])?);
    state.db.with_conn(insert).await.unwrap();
    let hidden = add(Some("p-other"), b"<svg><!-- not yours --></svg>");
    let hidden = state.db.with_conn(hidden).await.unwrap();
    let text = format!(
        "<img src='kronn-asset:{shown}'><img src='kronn-asset:{hidden}'><script>kronn.on('data',()=>{{}})</script>"
    );
    let first = artifact_export(&text, "print(1)", false);
    let page = artifact(&state, &first, None).await.unwrap().1.artifact;

    let export = |state: AppState, id: String| async move {
        let (path, query) = (axum::extract::Path(id), Default::default());
        let query = axum::extract::Query(query);
        let sent = crate::api::artifact_portability::export(State(state.clone()), path, query);
        let sent = axum::body::to_bytes(sent.await.into_body(), usize::MAX);
        let sent: serde_json::Value = serde_json::from_slice(&sent.await.unwrap()).unwrap();
        let sent = serde_json::to_vec(&sent["data"]).unwrap();
        let answer = pack(State(state), sent.into()).await;
        assert!(answer.status().is_success());
        let zip = axum::body::to_bytes(answer.into_body(), usize::MAX);
        unzipped(&zip.await.unwrap()).unwrap()
    };
    let files = export(state.clone(), page.id.clone()).await;
    let read = texts(&files);
    let html = &read["board/page/index.html"];
    assert!(html.contains("<script src=\"js/kronn/core.js\" data-kronn-export></script>"));
    assert!(!html.contains(&shown) && html.contains(&hidden), "{html}");
    let carried: Vec<_> = read
        .keys()
        .filter(|path| path.contains("/shared/"))
        .collect();
    assert_eq!(carried.len(), 1, "{carried:?}");
    assert!(!read.values().any(|text| text.contains("not yours")));
    assert!(
        read["board/README.md"].contains(&hidden),
        "{}",
        read["board/README.md"]
    );

    // Here the folder and the library give one id two contents: the edited picture is the folder's.
    let picture = |files: &std::collections::BTreeMap<String, Vec<u8>>| {
        let found = files.keys().find(|path| path.contains("/shared/"));
        found.unwrap().clone()
    };
    let shown_now = |conn: &rusqlite::Connection| {
        let sql = "SELECT count(*), (SELECT html FROM live_page_revisions
            ORDER BY revision DESC LIMIT 1) FROM live_page_revisions";
        let row = |row: &rusqlite::Row<'_>| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?));
        Ok(conn.query_row(sql, [], row)?)
    };
    let at_home = kronn(repo.path()).await;
    let image_here = at_home
        .db
        .with_conn(add(Some(PROJECT), image))
        .await
        .unwrap();
    let text = format!("<img src='kronn-asset:{image_here}'>");
    let made = artifact_export(&text, "print(1)", false);
    let made = artifact(&at_home, &made, None).await.unwrap().1.artifact;
    let mut home = export(at_home.clone(), made.id).await;
    home.insert(picture(&home), b"<svg><path id='home'/></svg>".to_vec());
    let update = Some(crate::models::BundleCopyUpdate::IfUnchanged);
    artifact(&at_home, &opened(&home).unwrap(), update)
        .await
        .unwrap();
    let (count, html) = at_home.db.with_conn(shown_now).await.unwrap();
    assert!(count == 2 && !html.contains(&image_here), "{html}");

    crate::core::child_env::set_var("KRONN_DATA_DIR", there.path());
    let other = kronn(repo.path()).await;
    let content = opened(&files).unwrap();
    let (preview, done) = artifact(&other, &content, None).await.unwrap();
    assert!(!preview.page_runtime_left_out);
    let id = done.artifact.id.clone();
    let kept = move |conn: &rusqlite::Connection| {
        let sql = "SELECT r.html, (SELECT group_concat(id) FROM assets WHERE project_id = ?2),
            (SELECT count(*) FROM live_page_revision_files)
            FROM live_page_revisions r WHERE r.page_id = ?1";
        let row = |row: &rusqlite::Row<'_>| Ok((row.get(0)?, row.get(1)?, row.get(2)?));
        Ok(conn.query_row(sql, [&id, PROJECT], row)?)
    };
    let (html, local, own): (String, String, i64) = other.db.with_conn(kept).await.unwrap();
    assert!(html.contains(&format!("kronn-asset:{local}")), "{html}");
    assert!(!html.contains("js/kronn") && own == 0, "{html}");

    // Nothing was changed there: what comes back is what left, under other numbers.
    let back = export(other, done.artifact.id).await;
    crate::core::child_env::set_var("KRONN_DATA_DIR", here.path());
    let content = opened(&back).unwrap();
    let hash = |content: &str| {
        let bundle: serde_json::Value = serde_json::from_str(content).unwrap();
        crate::db::repository_bundles::definition_hash(&bundle, "artifact").unwrap()
    };
    assert_eq!(hash(&content), hash(&opened(&files).unwrap()));
    let revisions = |conn: &rusqlite::Connection| {
        let sql = "SELECT count(*) FROM live_page_revisions";
        Ok(conn.query_row(sql, [], |row| row.get::<_, i64>(0))?)
    };
    let update = || Some(crate::models::BundleCopyUpdate::IfUnchanged);
    artifact(&state, &content, update()).await.unwrap();
    let same = state.db.with_conn(revisions).await.unwrap();
    assert_eq!(same, 1, "the same file under another id is no change");
    // Only the picture is edited, in the folder.
    let picture = back
        .keys()
        .find(|path| path.contains("/shared/"))
        .unwrap()
        .clone();
    let mut redrawn = back.clone();
    redrawn.insert(picture, b"<svg><path id='redrawn'/></svg>".to_vec());
    artifact(&state, &opened(&redrawn).unwrap(), update())
        .await
        .unwrap();
    let html = |conn: &rusqlite::Connection| {
        let sql = "SELECT html FROM live_page_revisions ORDER BY revision DESC LIMIT 1";
        Ok(conn.query_row(sql, [], |row| row.get::<_, String>(0))?)
    };
    let now = state.db.with_conn(html).await.unwrap();
    assert!(
        !now.contains(&shown) && now.contains("kronn-asset:"),
        "{now}"
    );
    assert_eq!(state.db.with_conn(revisions).await.unwrap(), 2);

    // An export someone wrote by hand gets nothing the page kept here does not name.
    let secret = add(Some(PROJECT), b"<svg><!-- not on the page --></svg>");
    let secret = state.db.with_conn(secret).await.unwrap();
    let forged = serde_json::json!({ "artifact": {
        "id": page.id, "title": "Board", "slug": "board", "datasets": [],
        "html": format!("<img src='kronn-asset:{secret}'>"),
    } });
    let wanted = state.db.with_conn(move |conn| {
        let mut forged = forged;
        Ok(crate::db::shared_files::wanted(conn, &mut forged)?.len())
    });
    assert_eq!(wanted.await.unwrap(), 0);

    let mut changed = back.clone();
    changed.insert("board/page/js/kronn/core.js".into(), b"mine()".to_vec());
    let update = Some(crate::models::BundleCopyUpdate::Overwrite);
    let (preview, done) = artifact(&state, &opened(&changed).unwrap(), update)
        .await
        .unwrap();
    assert!(preview.page_runtime_left_out);
    assert_eq!(done.artifact.id, page.id);
    let all = |conn: &rusqlite::Connection| {
        let html = "SELECT html FROM live_page_revisions ORDER BY revision DESC LIMIT 1";
        let html: String = conn.query_row(html, [], |row| row.get(0))?;
        let count = conn.query_row("SELECT count(*) FROM assets", [], |row| row.get(0))?;
        Ok((html, count))
    };
    let (html, count): (String, i64) = state.db.with_conn(all).await.unwrap();
    assert!(html.contains(&format!("kronn-asset:{shown}")), "{html}");
    assert_eq!(count, 4);
}
