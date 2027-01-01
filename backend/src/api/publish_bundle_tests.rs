use super::*;

use crate::models::ProjectRepositoryResourceStatus;

const NIGHTLY: &str = "automations/nightly/nightly.kronn-workflow.json";

fn git(root: &std::path::Path, args: &[&str]) {
    let output = crate::core::cmd::project_git_cmd()
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

fn write(root: &std::path::Path, relative: &str, text: &str) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn workflow_bundle(name: &str, payload: i64) -> String {
    serde_json::json!({
        "kind": "kronn.workflow", "version": 4, "exported_at": "2026-12-01T00:00:00Z",
        "workflow": {
            "id": "wf-source", "name": name, "project_id": "elsewhere",
            "trigger": {"type": "Manual"}, "actions": [], "safety": {}, "workspace_config": null,
            "concurrency_limit": null, "enabled": false,
            "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
            "steps": [{"name": "emit", "step_type": {"type": "JsonData"}, "agent": "ClaudeCode",
                "prompt_template": "", "mode": {"type": "Normal"},
                "json_data_payload": {"a": payload}}]}
    })
    .to_string()
}

fn repository() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q", "-b", "main"]);
    write(root.path(), NIGHTLY, &workflow_bundle("Nightly triage", 1));
    git(root.path(), &["add", "-A"]);
    git(root.path(), &["commit", "-q", "-m", "bundles"]);
    root
}

async fn kronn(repo: &std::path::Path) -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    let config = crate::core::config::default_config();
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(config));
    let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
    let path = repo.display().to_string();
    let insert = move |conn: &rusqlite::Connection| {
        let sql = "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p-bundles', 'P', ?1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')";
        Ok(conn.execute(sql, [&path])?)
    };
    state.db.with_conn(insert).await.unwrap();
    state
}

async fn bundle_content(
    state: &AppState,
    path: &str,
) -> ApiResponse<crate::models::RepositoryBundleContent> {
    let query = serde_json::from_value(serde_json::json!({ "path": path })).unwrap();
    crate::api::projects::repository_bundle_content(
        State(state.clone()),
        Path("p-bundles".into()),
        Query(query),
    )
    .await
    .0
}

async fn list_resources(state: &AppState) -> crate::models::ProjectRepositoryResources {
    let listed =
        crate::api::projects::repository_resources(State(state.clone()), Path("p-bundles".into()));
    listed.await.0.data.unwrap()
}

/// A workflow imported from the folder or the file at `path`, then changed here.
async fn imported_and_changed(state: &crate::AppState, path: &str) -> String {
    let content = bundle_content(state, path).await;
    let Json(imported) = crate::api::workflows::import_workflow(
        State(state.clone()),
        None,
        None,
        Json(crate::models::ImportWorkflowRequest {
            data_choices: Vec::new(),
            update_copy: None,
            update_seen: None,
            content: content.data.unwrap().content,
            project_id: Some("p-bundles".into()),
            skill_choices: vec![],
            connection_choices: vec![],
            keep_pasted: None,
            bundle_origin: Some(crate::models::RepositoryBundleOrigin {
                project_id: "p-bundles".into(),
                path: path.into(),
            }),
        }),
    )
    .await;
    assert!(imported.success, "{:?}", imported.error);
    let id = imported.data.unwrap().id;
    change_payload(state, &id, 10).await;
    id
}

async fn change_payload(state: &crate::AppState, id: &str, value: i64) {
    let id = id.to_string();
    let change = state.db.with_conn(move |conn| {
        let mut workflow = crate::db::workflows::get_workflow(conn, &id)?.expect("workflow");
        workflow.steps[0].json_data_payload = Some(serde_json::json!({"a": value}));
        crate::db::workflows::update_workflow(conn, &workflow)?;
        Ok(())
    });
    change.await.unwrap();
}

async fn publish_bundle(
    state: &crate::AppState,
    path: &str,
    seen: bool,
) -> ApiResponse<crate::models::PublishedRepositoryBundle> {
    // What the row shows when the person agrees.
    let listed = list_resources(state).await.bundles;
    let row = listed.into_iter().find(|bundle| bundle.path == path);
    let replace = row.filter(|_| seen).map(|row| row.repository_fingerprint);
    publish_over_seen(state, path, replace).await
}

async fn publish_over_seen(
    state: &crate::AppState,
    path: &str,
    replace: Option<String>,
) -> ApiResponse<crate::models::PublishedRepositoryBundle> {
    publish(
        State(state.clone()),
        Path("p-bundles".into()),
        None,
        None,
        Json(crate::models::PublishRepositoryBundleRequest {
            path: path.into(),
            replace,
        }),
    )
    .await
    .0
}

/// What was imported is written again where it sits; HEAD stays what an import reads, and
/// the row says so until a person commits.
#[tokio::test]
async fn a_bundle_is_published_again_where_it_sits() {
    use ProjectRepositoryResourceStatus as Status;
    let root = repository();
    let state = kronn(root.path()).await;
    let at = |path: &str| root.path().join(path);
    let read = |path: &str| std::fs::read_to_string(at(path)).unwrap_or_default();
    let commit = || {
        git(root.path(), &["add", "-A"]);
        git(root.path(), &["commit", "-q", "-m", "x"]);
    };
    let export: serde_json::Value =
        serde_json::from_str(&workflow_bundle("Nightly triage", 1)).unwrap();
    let (_, files) = bundle_folder::pack(export).unwrap();
    for (path, bytes) in &files {
        let inside = path.split_once('/').unwrap().1;
        write(
            root.path(),
            &format!("team/night/{inside}"),
            std::str::from_utf8(bytes).unwrap(),
        );
    }
    write(root.path(), "team/night/notes.txt", "ours");
    commit();
    let path = "team/night/kronn-workflow.json";
    let definition = "team/night/workflow.json";
    let row = || async {
        let listed = list_resources(&state).await;
        let found = listed.bundles.into_iter().find(|b| b.path == path).unwrap();
        (found.status, found.uncommitted)
    };
    assert!(
        !publish_bundle(&state, path, false).await.success,
        "never imported"
    );
    let id = imported_and_changed(&state, path).await;
    assert_eq!(row().await, (Status::KronnNewer, false));

    // A change nobody committed is not lost, whatever is asked.
    let committed = read(definition);
    write(root.path(), definition, "{}");
    let refused = publish_bundle(&state, path, true).await.error.unwrap();
    assert!(refused.contains(definition), "{refused}");
    assert_eq!(read(definition), "{}");
    write(root.path(), definition, &committed);

    let done = publish_bundle(&state, path, false).await;
    assert!(done.success, "{:?}", done.error);
    assert_ne!(read(definition), committed);
    assert!(read(definition).contains("10"));
    assert_eq!(read("team/night/notes.txt"), "ours");
    assert!(read("team/night/README.md").contains("Nightly triage"));
    assert_eq!(row().await, (Status::UpToDate, true));
    let head = bundle_content(&state, path).await.data.unwrap();
    let head: serde_json::Value = serde_json::from_str(&head.content).unwrap();
    assert_eq!(head["workflow"]["steps"][0]["json_data_payload"]["a"], 1);

    // Published again before any commit, then a file of it removed by hand.
    change_payload(&state, &id, 11).await;
    assert_eq!(row().await, (Status::KronnNewer, true));
    assert!(publish_bundle(&state, path, false).await.success);
    assert!(read(definition).contains("11"));
    let published = read(definition);
    std::fs::remove_file(at(definition)).unwrap();
    assert_eq!(row().await, (Status::KronnNewer, false));
    assert!(!publish_bundle(&state, path, false).await.success);
    write(root.path(), definition, &published);

    git(root.path(), &["switch", "-q", "-c", "published"]);
    commit();
    assert_eq!(row().await, (Status::UpToDate, false));
    write(root.path(), "elsewhere.txt", "x");
    commit();
    assert_eq!(row().await, (Status::UpToDate, false), "another commit");

    // The branch that never had it is behind; the one that had it and moved is ahead.
    git(root.path(), &["switch", "-q", "main"]);
    assert_eq!(row().await, (Status::KronnNewer, false));
    git(root.path(), &["switch", "-q", "published"]);
    write(root.path(), definition, &published.replace("11", "12"));
    commit();
    assert_eq!(row().await, (Status::RepositoryNewer, false));
    change_payload(&state, &id, 13).await;
    assert_eq!(row().await, (Status::Conflict, false));
    let refused = publish_bundle(&state, path, false).await;
    assert!(refused.error.unwrap().contains("later version"));
    assert!(read(definition).contains("12"));
    assert!(publish_bundle(&state, path, true).await.success);
    assert!(read(definition).contains("13"));
    commit();
    assert_eq!(row().await, (Status::UpToDate, false));
    git(root.path(), &["revert", "--no-edit", "HEAD"]);
    assert_eq!(row().await, (Status::RepositoryNewer, false));
}

/// The single file of before becomes the folder, in the same place.
#[tokio::test]
async fn a_single_file_published_again_becomes_a_folder() {
    let root = repository();
    let state = kronn(root.path()).await;
    imported_and_changed(&state, NIGHTLY).await;
    write(root.path(), ".gitignore", "workflow.json\n");
    let refused = publish_bundle(&state, NIGHTLY, false).await.error.unwrap();
    assert!(refused.contains("Git ignores"), "{refused}");
    assert!(root.path().join(NIGHTLY).is_file());
    std::fs::remove_file(root.path().join(".gitignore")).unwrap();

    let done = publish_bundle(&state, NIGHTLY, false).await;
    let path = done.data.expect("published").path;
    assert_eq!(path, "automations/nightly/kronn-workflow.json");
    assert!(!root.path().join(NIGHTLY).exists());
    let listed = list_resources(&state).await.bundles;
    let row = listed.iter().find(|b| b.path == NIGHTLY).unwrap();
    assert!(row.uncommitted);
    git(root.path(), &["add", "-A"]);
    git(root.path(), &["commit", "-q", "-m", "folder"]);
    let listed = list_resources(&state).await.bundles;
    assert!(!listed.iter().any(|b| b.path == NIGHTLY));
    let row = listed.iter().find(|b| b.path == path).unwrap();
    assert_eq!(row.status, ProjectRepositoryResourceStatus::UpToDate);
}

/// Nothing that belongs to no export is replaced or removed, committed or not.
#[tokio::test]
async fn a_file_of_someone_else_stays() {
    let root = repository();
    let at = |path: &str| root.path().join(path);
    let read = |path: &str| std::fs::read_to_string(at(path)).unwrap_or_default();
    let mine = "automations/nightly/workflow.json";
    write(root.path(), mine, "mine");
    git(root.path(), &["add", "-A"]);
    git(root.path(), &["commit", "-q", "-m", "a file of mine"]);
    let state = kronn(root.path()).await;
    let id = imported_and_changed(&state, NIGHTLY).await;
    let refused = publish_bundle(&state, NIGHTLY, false).await.error.unwrap();
    assert!(refused.contains("no file of this export"), "{refused}");
    assert_eq!(read(mine), "mine");
    assert!(at(NIGHTLY).is_file());

    git(root.path(), &["rm", "-q", mine]);
    git(root.path(), &["commit", "-q", "-m", "gone"]);
    assert!(publish_bundle(&state, NIGHTLY, false).await.success);
    // The file the folder replaced comes back by hand: it is a person's now.
    write(root.path(), NIGHTLY, "a note");
    change_payload(&state, &id, 11).await;
    let again = publish_bundle(&state, NIGHTLY, false).await;
    assert!(again.success, "{:?}", again.error);
    assert_eq!(read(NIGHTLY), "a note");
    assert!(read(mine).contains("11"));
}

/// A person agrees to replace the commit they were shown, not one that came after.
#[tokio::test]
async fn a_commit_nobody_was_shown_is_not_replaced() {
    let root = repository();
    let state = kronn(root.path()).await;
    imported_and_changed(&state, NIGHTLY).await;
    let commit = |payload: i64| {
        let bundle = workflow_bundle("Nightly triage", payload);
        write(root.path(), NIGHTLY, &bundle);
        git(root.path(), &["commit", "-q", "-am", "later"]);
    };
    commit(2);
    let listed = list_resources(&state).await.bundles;
    let shown = listed[0].repository_fingerprint.clone();
    commit(3);
    let refused = publish_over_seen(&state, NIGHTLY, Some(shown)).await;
    assert!(refused.error.unwrap().contains("later version"));
    assert!(publish_bundle(&state, NIGHTLY, true).await.success);
}

/// The manifest may name its script otherwise than Kronn would: the file at the name Kronn
/// gives is then somebody's, committed or not.
#[tokio::test]
async fn only_a_file_the_manifest_names_is_replaced() {
    let root = repository();
    let mut bundle: serde_json::Value =
        serde_json::from_str(&workflow_bundle("Reader", 1)).unwrap();
    bundle["workflow"]["exec_allowlist"] = serde_json::json!(["python3"]);
    let step = &mut bundle["workflow"]["steps"][0];
    step["name"] = "read".into();
    step["step_type"]["type"] = "Exec".into();
    step["exec_command"] = "python3".into();
    step["exec_args"] = serde_json::json!(["-c", "print(1)"]);
    step["json_data_payload"] = serde_json::Value::Null;
    let (_, files) = crate::core::bundle_folder::pack(bundle).unwrap();
    let mut manifest = String::new();
    for (path, bytes) in files {
        let text = String::from_utf8(bytes).unwrap();
        let path = path.replace("scripts/read.py", "scripts/custom.py");
        let text = text.replace("scripts/read.py", "scripts/custom.py");
        write(root.path(), &format!("automations/{path}"), &text);
        if path.ends_with("kronn-workflow.json") {
            manifest = format!("automations/{path}");
        }
    }
    let folder = manifest.rsplit_once('/').unwrap().0;
    let at = |file: &str| root.path().join(format!("{folder}/{file}"));
    assert!(at("scripts/custom.py").is_file());
    write(root.path(), &format!("{folder}/scripts/read.py"), "mine");
    // A person's README, which a step also takes for its prompt.
    let definition = format!("{folder}/workflow.json");
    let text = std::fs::read_to_string(root.path().join(&definition)).unwrap();
    let mut value: serde_json::Value = serde_json::from_str(&text).unwrap();
    value["steps"][0]["prompt_template"] = serde_json::json!({"file": "README.md"});
    write(root.path(), &definition, &value.to_string());
    write(root.path(), &format!("{folder}/README.md"), "# Ours\n");
    git(root.path(), &["add", "-A"]);
    git(root.path(), &["commit", "-q", "-m", "a script of mine"]);

    let state = kronn(root.path()).await;
    imported_and_changed(&state, &manifest).await;
    let refused = publish_bundle(&state, &manifest, false)
        .await
        .error
        .unwrap();
    assert!(refused.contains("no file of this export"), "{refused}");
    let mine = std::fs::read_to_string(at("scripts/read.py")).unwrap();
    assert_eq!(mine, "mine");

    git(
        root.path(),
        &["rm", "-q", &format!("{folder}/scripts/read.py")],
    );
    git(root.path(), &["commit", "-q", "-m", "gone"]);
    let done = publish_bundle(&state, &manifest, true).await;
    assert!(done.success, "{:?}", done.error);
    assert!(at("scripts/read.py").is_file());
    assert!(!at("scripts/custom.py").exists(), "the export's own: moved");
    let readme = std::fs::read_to_string(at("README.md")).unwrap();
    assert!(readme.contains("# Ours"), "{readme}");
}
