//! KT-1751 fourth review — the project handlers keep the lane snapshot's
//! registry in step with the project table. A missing call is a widening (a
//! nested project would run the outer project's list), so each wiring is
//! pinned through the real handler.

use super::*;
use crate::core::task_worker_lane_settings::registry_tests::project;
use crate::core::task_worker_lane_settings::{
    forget_project, test_guard, validation_executables_for,
};
use crate::models::{LaneWarmConfig, ProjectWorkspace};

fn test_state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS)
}

async fn seed(state: &AppState, id: &str, path: &std::path::Path) {
    let row = project(id, path, None);
    state
        .db
        .with_conn(move |conn| {
            crate::db::projects::insert_project(conn, &row)?;
            Ok::<_, anyhow::Error>(())
        })
        .await
        .expect("insert project");
}

/// The real workspace save publishes the project's list.
async fn list_through_save(state: &AppState, id: &str, entries: &[&str]) {
    let saved = set_project_workspace(
        State(state.clone()),
        Path(id.into()),
        Json(Some(ProjectWorkspace {
            lane_warm: LaneWarmConfig {
                validation_executables: Some(entries.iter().map(|e| e.to_string()).collect()),
                ..LaneWarmConfig::default()
            },
            ..ProjectWorkspace::default()
        })),
    )
    .await;
    assert!(saved.0.success, "{:?}", saved.0.error);
}

#[tokio::test]
async fn an_added_sub_folder_owns_its_tree_until_it_is_deleted() {
    let _owner = test_guard::exclusive_async().await;
    let root = tempfile::tempdir().unwrap();
    let mono = root.path().canonicalize().unwrap().join("mono");
    let sub = mono.join("sub");
    std::fs::create_dir_all(sub.join("src")).unwrap();
    let state = test_state();
    seed(&state, "mono", &mono).await;
    list_through_save(&state, "mono", &["outer-tool"]).await;

    let added = add_folder(
        State(state.clone()),
        Json(AddFolderRequest {
            path: sub.display().to_string(),
            name: None,
        }),
    )
    .await;
    assert!(added.0.success, "{:?}", added.0.error);
    let sub_id = added.0.data.expect("the added project").id;
    let while_registered = validation_executables_for(&sub.join("src"));

    let deleted = delete(
        State(state.clone()),
        Path(sub_id),
        Query(DeleteProjectQuery { hard: false }),
    )
    .await;
    assert!(deleted.0.success, "{:?}", deleted.0.error);
    let after_delete = validation_executables_for(&sub.join("src"));
    forget_project(&mono);

    assert!(
        while_registered.is_empty(),
        "the added sub-folder got {while_registered:?}"
    );
    assert_eq!(
        after_delete,
        vec!["outer-tool".to_string()],
        "once deleted, the sub-folder is the outer project's again"
    );
}

/// Two rows can hold one folder (a trailing `/` on add-folder): deleting one
/// leaves the other's list in force, as its stored workspace still says.
#[tokio::test]
async fn deleting_a_duplicate_leaves_the_live_projects_list_in_force() {
    let _owner = test_guard::exclusive_async().await;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().canonicalize().unwrap().join("twice");
    std::fs::create_dir_all(&dir).unwrap();
    let state = test_state();
    seed(&state, "live", &dir).await;
    // The same folder under another spelling: the table takes both rows.
    let spelled = std::path::PathBuf::from(format!("{}/", dir.display()));
    seed(&state, "duplicate", &spelled).await;
    list_through_save(&state, "live", &["live-tool"]).await;

    let deleted = delete(
        State(state.clone()),
        Path("duplicate".into()),
        Query(DeleteProjectQuery { hard: false }),
    )
    .await;
    assert!(deleted.0.success, "{:?}", deleted.0.error);
    let after_delete = validation_executables_for(&dir);
    forget_project(&dir);

    assert_eq!(after_delete, vec!["live-tool".to_string()]);
}

#[tokio::test]
async fn a_remap_moves_the_projects_list_and_registration_to_the_new_path() {
    let _shared = test_guard::shared_async().await;
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let old = base.join("old");
    let new = base.join("new");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    let state = test_state();
    seed(&state, "p", &old).await;
    list_through_save(&state, "p", &["remap-tool"]).await;

    let remapped = remap_path(
        State(state.clone()),
        Path("p".into()),
        Json(serde_json::json!({ "path": new.display().to_string() })),
    )
    .await;
    assert!(remapped.0.success, "{:?}", remapped.0.error);
    let at_new = validation_executables_for(&new);
    let at_old = validation_executables_for(&old);
    forget_project(&new);
    forget_project(&old);

    assert_eq!(at_new, vec!["remap-tool".to_string()]);
    assert!(at_old.is_empty(), "the old path kept {at_old:?}");
}

/// KT-1981: a project added through the API has Kronn's tools in its agent
/// configuration at once, not after a restart or a first discussion.
#[tokio::test]
#[serial_test::serial] // reads the bridge script path and the host-sync environment
async fn a_project_added_through_the_api_gets_the_kronn_tools_at_once() {
    let _owner = test_guard::exclusive_async().await;
    if crate::agents::runner::disc_introspection_mcp_command_for_shared_config().is_none() {
        return; // no bridge script on this host: nothing to write
    }
    let root = tempfile::tempdir().unwrap();
    let state = test_state();
    for (name, with_git) in [("plain", false), ("repo", true)] {
        let dir = root.path().canonicalize().unwrap().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let created = if with_git {
            create(
                State(state.clone()),
                Json(DetectedRepo {
                    path: dir.to_string_lossy().into_owned(),
                    name: name.into(),
                    remote_url: None,
                    branch: "main".into(),
                    ai_configs: vec![],
                    has_project: false,
                    hidden: false,
                }),
            )
            .await
        } else {
            add_folder(
                State(state.clone()),
                Json(AddFolderRequest {
                    path: dir.to_string_lossy().into_owned(),
                    name: None,
                }),
            )
            .await
        };
        assert!(created.0.success, "{:?}", created.0.error);
        assert!(
            created.0.data.as_ref().unwrap().mcp_sync_report.is_some(),
            "{name}: missing sync receipt"
        );
        let written = std::fs::read_to_string(dir.join(".mcp.json"))
            .unwrap_or_else(|e| panic!("{name}: no .mcp.json after creation: {e}"));
        assert!(written.contains("kronn-internal"), "{name}: {written}");
        forget_project(&dir);
    }

    // A repository sent back a second time is refused, not registered twice.
    let repo = root.path().canonicalize().unwrap().join("repo");
    let entry = || DetectedRepo {
        path: repo.to_string_lossy().into_owned(),
        name: "repo".into(),
        remote_url: None,
        branch: "main".into(),
        ai_configs: vec![],
        has_project: true,
        hidden: false,
    };
    let again = create(State(state.clone()), Json(entry())).await;
    assert!(
        !again.0.success,
        "a second registration of the same path passed"
    );

    // A path that is no directory is registered as before, and nothing is
    // created on disk for it.
    let absent = root.path().canonicalize().unwrap().join("absent");
    let created = create(
        State(state.clone()),
        Json(DetectedRepo {
            path: absent.to_string_lossy().into_owned(),
            name: "absent".into(),
            ..entry()
        }),
    )
    .await;
    assert!(created.0.success, "{:?}", created.0.error);
    assert!(
        !absent.exists(),
        "the sync created the missing project folder"
    );
    forget_project(&absent);
}

/// The personal-settings value of a project reaches the process through the
/// real workspace save, and a save without it hands the project back to the
/// global value.
#[tokio::test]
#[serial_test::serial(agent_user_config)]
async fn a_saved_personal_settings_value_reaches_the_process_and_is_removed() {
    use crate::core::agent_user_config::{global_reads, reads_for, set_project};
    // It reads the global value other tests flip (the serial key) and a snapshot
    // rebuild would replace the project's value under it (the shared guard).
    let _shared = test_guard::shared_async().await;
    let root = tempfile::tempdir().unwrap();
    let state = test_state();
    seed(&state, "p-user-config-save", root.path()).await;
    let save = |value: Option<bool>| {
        set_project_workspace(
            State(state.clone()),
            Path("p-user-config-save".into()),
            Json(Some(ProjectWorkspace {
                agents_read_user_config: value,
                lane_warm: LaneWarmConfig {
                    validation_executables: Some(vec!["tool".into()]),
                    ..LaneWarmConfig::default()
                },
                ..ProjectWorkspace::default()
            })),
        )
    };
    let saved = save(Some(!global_reads())).await;
    assert!(saved.0.success, "{:?}", saved.0.error);
    let own = reads_for(Some("p-user-config-save"));
    let saved = save(None).await;
    assert!(saved.0.success, "{:?}", saved.0.error);
    let back = reads_for(Some("p-user-config-save"));
    let global = global_reads();
    set_project("p-user-config-save", None);
    crate::core::task_worker_lane_settings::forget_project(root.path());
    assert_eq!(own, !global, "the save did not publish the project's value");
    assert_eq!(back, global, "removing the value did not unpublish it");
}

/// A personal-settings value saved alone (no lane warm-up, no hook, nothing else
/// in the workspace) is stored, comes back from the database, and a rebuild of
/// the process state from the reloaded projects publishes it again.
#[tokio::test]
#[serial_test::serial(agent_user_config)]
async fn a_personal_settings_value_saved_alone_survives_a_reload_from_the_database() {
    use crate::core::agent_user_config::{global_reads, reads_for, set_project};
    let _shared = test_guard::shared_async().await;
    let root = tempfile::tempdir().unwrap();
    let state = test_state();
    seed(&state, "p-user-config-alone", root.path()).await;
    let value = !global_reads();
    let saved = set_project_workspace(
        State(state.clone()),
        Path("p-user-config-alone".into()),
        Json(Some(ProjectWorkspace {
            agents_read_user_config: Some(value),
            ..ProjectWorkspace::default()
        })),
    )
    .await;
    assert!(saved.0.success, "{:?}", saved.0.error);

    let reloaded = state
        .db
        .with_conn(crate::db::projects::list_projects)
        .await
        .expect("reload the projects");
    let stored = reloaded
        .iter()
        .find(|project| project.id == "p-user-config-alone")
        .and_then(|project| project.workspace.as_ref())
        .and_then(|workspace| workspace.agents_read_user_config);

    // A fresh process: nothing published, then the reloaded table.
    set_project("p-user-config-alone", None);
    let before_reload = reads_for(Some("p-user-config-alone"));
    crate::core::agent_user_config::set_projects(&reloaded);
    let after_reload = reads_for(Some("p-user-config-alone"));
    crate::core::agent_user_config::set_projects(&[]);
    crate::core::task_worker_lane_settings::forget_project(root.path());

    assert_eq!(stored, Some(value), "the lone value was not persisted");
    assert_eq!(before_reload, global_reads());
    assert_eq!(after_reload, value, "the reloaded value was not published");
}
