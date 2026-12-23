//! KT-1030 — the shipped « Ma Todo » workflows, run by the real runner: each
//! action publishes the new board itself and tells open Pages at once.

use super::*;

async fn run_with(
    state: &crate::AppState,
    tokens: &crate::models::TokensConfig,
    agents: &crate::models::AgentsConfig,
    workflow: &Workflow,
    values: &[(&str, &str)],
) -> WorkflowRun {
    let mut run = pending_run(&uuid::Uuid::new_v4().to_string(), &workflow.id);
    let run_db = run.clone();
    let secret = state.config.read().await.encryption_secret.clone().unwrap();
    let values: std::collections::HashMap<String, String> = values
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    state
        .db
        .with_conn(move |conn| {
            crate::db::workflows::insert_run(conn, &run_db)?;
            let key = crate::core::crypto::parse_secret(&secret).map_err(anyhow::Error::msg)?;
            crate::db::execution_variable_snapshots::insert(
                conn,
                crate::db::execution_variable_snapshots::NewSnapshot {
                    run_kind: "workflow",
                    run_id: &run_db.id,
                    project_id: None,
                    environment_ref: "project_mcp_configs",
                    resolved_at: chrono::Utc::now(),
                    retention_days: 30,
                    expires_at: Some(chrono::Utc::now() + chrono::Duration::days(30)),
                    values: &values,
                    provenance: &[],
                },
                &key,
            )?;
            Ok(())
        })
        .await
        .unwrap();
    execute_run(
        state.clone(),
        workflow,
        &mut run,
        tokens,
        agents,
        None,
        None,
        None,
    )
    .await
    .expect("run");
    run
}

/// `(title, column)` of the published board, markers left out.
async fn published(state: &crate::AppState, page_id: &str) -> Vec<(String, String)> {
    let page_id = page_id.to_string();
    let detail = state
        .db
        .with_conn(move |conn| crate::db::live_pages::get_live_page(conn, &page_id))
        .await
        .unwrap()
        .unwrap();
    let dataset = detail
        .datasets
        .into_iter()
        .find(|d| d.dataset.name == "todo")
        .unwrap();
    dataset
        .dataset
        .current
        .unwrap_or_default()
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.get("sentinel").is_none())
        .map(|row| {
            (
                row["title"].as_str().unwrap().into(),
                row["column"].as_str().unwrap().into(),
            )
        })
        .collect()
}

#[tokio::test]
async fn add_move_and_done_work_end_to_end_on_the_shipped_definitions() {
    let (state, tokens, agents) = test_state_and_configs();
    let status = state
        .db
        .with_conn(|conn| {
            crate::core::default_todo::ensure_installed(conn, "en")?;
            crate::core::default_todo::status(conn)
        })
        .await
        .unwrap();
    let page_id = status.page_id.clone().unwrap();
    let ids = status.workflow_ids.clone();
    let workflows = state
        .db
        .with_conn(move |conn| {
            ids.iter()
                .map(|id| {
                    crate::db::workflows::get_workflow(conn, id)?
                        .ok_or_else(|| anyhow::anyhow!("workflow {id} is missing"))
                })
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .await
        .unwrap();
    let by_name = |suffix: &str| {
        workflows
            .iter()
            .find(|w| w.name.ends_with(suffix))
            .unwrap_or_else(|| panic!("no workflow {suffix}"))
            .clone()
    };
    let (add, mv, toggle) = (by_name("— add"), by_name("— move"), by_name("— done"));
    let mut events = state.ws_broadcast.subscribe();

    let first = run_with(
        &state,
        &tokens,
        &agents,
        &add,
        &[
            ("title", "Write the doc"),
            ("description", "## Why\n- users"),
        ],
    )
    .await;
    assert_eq!(first.status, RunStatus::Success, "{:?}", first.step_results);
    let second = run_with(
        &state,
        &tokens,
        &agents,
        &add,
        &[("title", "Ship it"), ("tags", "release")],
    )
    .await;
    assert_eq!(
        second.status,
        RunStatus::Success,
        "{:?}",
        second.step_results
    );
    assert_eq!(
        published(&state, &page_id).await,
        vec![
            ("Ship it".into(), "todo".into()),
            ("Write the doc".into(), "todo".into())
        ]
    );
    let mut pushes = 0;
    while let Ok(event) = events.try_recv() {
        if matches!(event, crate::models::WsMessage::LivePageDataChanged { page_id: ref id, .. } if *id == page_id)
        {
            pushes += 1;
        }
    }
    assert_eq!(pushes, 2, "each publish tells open pages at once");

    let rows = state
        .db
        .with_conn(|conn| crate::workflows::task_board_step::board_rows(conn, "todo", 15))
        .await
        .unwrap();
    let doc = rows.iter().find(|r| r["title"] == "Write the doc").unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    let moved = run_with(
        &state,
        &tokens,
        &agents,
        &mv,
        &[
            ("task", &doc),
            ("before", "__col_in_progress__"),
            ("column", "__col_in_progress__"),
        ],
    )
    .await;
    assert_eq!(moved.status, RunStatus::Success, "{:?}", moved.step_results);
    assert_eq!(
        published(&state, &page_id).await,
        vec![
            ("Ship it".into(), "todo".into()),
            ("Write the doc".into(), "in_progress".into())
        ]
    );

    let done = run_with(&state, &tokens, &agents, &toggle, &[("task", &doc)]).await;
    assert_eq!(done.status, RunStatus::Success, "{:?}", done.step_results);
    assert_eq!(
        published(&state, &page_id).await,
        vec![
            ("Ship it".into(), "todo".into()),
            ("Write the doc".into(), "done".into())
        ]
    );

    // A refused move publishes nothing: the page keeps the board it had.
    let before = published(&state, &page_id).await;
    let refused = run_with(
        &state,
        &tokens,
        &agents,
        &mv,
        &[
            ("task", "KT-999999"),
            ("before", "__col_done__"),
            ("column", "__col_done__"),
        ],
    )
    .await;
    assert_eq!(refused.status, RunStatus::Failed);
    assert_eq!(published(&state, &page_id).await, before);
}

#[tokio::test]
async fn no_scheduled_refresh_is_installed() {
    let (state, _tokens, _agents) = test_state_and_configs();
    let triggers = state
        .db
        .with_conn(|conn| {
            crate::core::default_todo::ensure_installed(conn, "fr")?;
            let ids = crate::core::default_todo::status(conn)?.workflow_ids;
            ids.iter()
                .map(|id| {
                    Ok(crate::db::workflows::get_workflow(conn, id)?
                        .ok_or_else(|| anyhow::anyhow!("workflow {id} is missing"))?
                        .trigger)
                })
                .collect::<anyhow::Result<Vec<_>>>()
        })
        .await
        .unwrap();
    assert_eq!(triggers.len(), 6);
    assert!(triggers
        .iter()
        .all(|t| matches!(t, WorkflowTrigger::Manual)));
}

#[tokio::test]
async fn a_title_only_edit_keeps_a_long_unicode_description_byte_for_byte() {
    let (state, tokens, agents) = test_state_and_configs();
    let description = format!("## Contexte\n{}\nfin 🦀👩‍💻\n", "é漢字🙂 ".repeat(500));
    assert!(description.chars().count() > 2000);
    let wanted = description.clone();
    let (status, task_id) = state
        .db
        .with_conn(move |conn| {
            let task = crate::db::planning::create_task(
                conn,
                &crate::models::CreatePlanningTaskRequest {
                    title: "Long one".into(),
                    discussion_id: None,
                    idempotency_key: None,
                    description: wanted,
                    status: crate::models::PlanningTaskStatus::Todo,
                    priority: Default::default(),
                    parent_id: None,
                    project_ids: vec![],
                    tags: vec!["todo".into()],
                    definition_of_done: vec![],
                    links: vec![],
                    actor: Default::default(),
                },
            )?;
            crate::core::default_todo::ensure_installed(conn, "en")?;
            Ok((crate::core::default_todo::status(conn)?, task.summary.id))
        })
        .await
        .unwrap();
    let page_id = status.page_id.clone().unwrap();
    let (edit, refresh) = {
        let ids = status.workflow_ids.clone();
        state
            .db
            .with_conn(move |conn| {
                let all = ids
                    .iter()
                    .map(|id| {
                        crate::db::workflows::get_workflow(conn, id)?
                            .ok_or_else(|| anyhow::anyhow!("workflow {id} is missing"))
                    })
                    .collect::<anyhow::Result<Vec<_>>>()?;
                let pick = |suffix: &str| {
                    all.iter()
                        .find(|w| w.name.ends_with(suffix))
                        .cloned()
                        .ok_or_else(|| anyhow::anyhow!("no workflow ends with {suffix}"))
                };
                Ok((pick("— edit")?, pick("— refresh")?))
            })
            .await
            .unwrap()
    };
    let refreshed = run_with(&state, &tokens, &agents, &refresh, &[]).await;
    assert_eq!(
        refreshed.status,
        RunStatus::Success,
        "{:?}",
        refreshed.step_results
    );

    // The card is pre-filled exactly as a reader opening « ✎ » sees it.
    let (page, task) = (page_id.clone(), task_id.clone());
    let prefill = state
        .db
        .with_conn(move |conn| {
            let action = crate::db::live_page_actions::list_for_live_page(conn, &page)?
                .into_iter()
                .find(|a| a.action_ref == "todo-edit")
                .ok_or_else(|| anyhow::anyhow!("todo-edit is missing"))?;
            crate::db::live_page_actions::prefill_values(
                conn,
                &action.id,
                &std::collections::HashMap::from([("task".to_string(), task)]),
            )
        })
        .await
        .unwrap();
    assert_eq!(
        prefill["description"], description,
        "the card shows the whole text"
    );

    let edited = run_with(
        &state,
        &tokens,
        &agents,
        &edit,
        &[
            ("task", &task_id),
            ("title", "Renamed"),
            ("description", &prefill["description"]),
        ],
    )
    .await;
    assert_eq!(
        edited.status,
        RunStatus::Success,
        "{:?}",
        edited.step_results
    );
    let stored = state
        .db
        .with_conn(move |conn| {
            crate::db::planning::get_task(conn, &task_id)?
                .ok_or_else(|| anyhow::anyhow!("the task is missing"))
        })
        .await
        .unwrap();
    assert_eq!(stored.summary.title, "Renamed");
    assert_eq!(stored.description.as_bytes(), description.as_bytes());
}

// KT-2210 — where a TaskBoard run acts.

async fn launch_and_run(
    state: &crate::AppState,
    tokens: &crate::models::TokensConfig,
    agents: &crate::models::AgentsConfig,
    workflow_id: &str,
    values: &[(&str, &str)],
    launch: crate::core::launch_context::LaunchContext,
) -> WorkflowRun {
    let values = values
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    let (workflow, mut run) = crate::api::workflows::create_manual_run(
        state,
        workflow_id,
        values,
        Default::default(),
        launch,
    )
    .await
    .expect("admitted");
    execute_run(
        state.clone(),
        &workflow,
        &mut run,
        tokens,
        agents,
        None,
        None,
        None,
    )
    .await
    .expect("run");
    run
}

async fn task_projects(state: &crate::AppState, title: &str) -> Vec<String> {
    let title = title.to_string();
    state
        .db
        .with_read_conn(move |conn| {
            let id: String = conn.query_row(
                "SELECT id FROM planning_tasks WHERE title = ?1",
                [&title],
                |row| row.get(0),
            )?;
            Ok(crate::db::planning::get_task(conn, &id)?
                .ok_or_else(|| anyhow::anyhow!("task {title} is missing"))?
                .summary
                .project_ids)
        })
        .await
        .unwrap()
}

/// Registers `project` on a fresh directory, removed when the returned guard drops.
async fn register(state: &crate::AppState, project: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    crate::api::other_projects_fixture::register_project(
        state,
        project,
        project,
        dir.path().to_str().unwrap(),
        serde_json::json!({}),
    )
    .await;
    dir
}

/// « Ma Todo » declares no project. Launched from a project's room or page, or
/// by an agent of a project through `/api/mcp/workflow-trigger` (the bridge
/// names the token's project), its run gets that project, and its board stays
/// the personal list all the same.
#[tokio::test]
async fn ma_todo_launched_for_a_project_stays_the_personal_list() {
    let (state, tokens, agents) = test_state_and_configs();
    let project = "kt2210-room-project";
    let _dir = register(&state, project).await;
    let status = state
        .db
        .with_conn(|conn| {
            crate::core::default_todo::ensure_installed(conn, "en")?;
            crate::core::default_todo::status(conn)
        })
        .await
        .unwrap();
    let page_id = status.page_id.clone().unwrap();
    let ids = status.workflow_ids.clone();
    let add = state
        .db
        .with_conn(move |conn| {
            for id in &ids {
                let workflow = crate::db::workflows::get_workflow(conn, id)?
                    .ok_or_else(|| anyhow::anyhow!("workflow {id} is missing"))?;
                if workflow.name.ends_with("— add") {
                    return Ok(workflow);
                }
            }
            Err(anyhow::anyhow!("no add workflow"))
        })
        .await
        .unwrap();
    assert_eq!(add.project_id, None, "« Ma Todo » declares no project");
    assert!(add.project_scope.is_none());
    let launches = [
        (
            "From the project's room",
            crate::core::launch_context::LaunchContext {
                project_id: Some(project.into()),
                ..Default::default()
            },
        ),
        (
            "From a project agent's trigger",
            crate::core::launch_context::LaunchContext {
                requested_project_id: Some(project.into()),
                ..Default::default()
            },
        ),
    ];
    for (title, launch) in launches {
        let run = launch_and_run(
            &state,
            &tokens,
            &agents,
            &add.id,
            &[("title", title)],
            launch,
        )
        .await;
        assert_eq!(run.status, RunStatus::Success, "{:?}", run.step_results);
        assert_eq!(
            run.project_id.as_deref(),
            Some(project),
            "the run's project"
        );
        assert!(
            task_projects(&state, title).await.is_empty(),
            "{title}: the task stays personal"
        );
    }
    let mut titles: Vec<String> = published(&state, &page_id)
        .await
        .into_iter()
        .map(|(title, _)| title)
        .collect();
    titles.sort();
    assert_eq!(
        titles,
        vec!["From a project agent's trigger", "From the project's room"],
        "the personal page shows the personal list"
    );
}

/// A workflow with a home project: its board acts in the run's project.
#[tokio::test]
async fn a_project_workflow_board_acts_in_its_project() {
    let (state, tokens, agents) = test_state_and_configs();
    let project = "kt2210-home-project";
    let _dir = register(&state, project).await;
    let workflow: Workflow = serde_json::from_value(serde_json::json!({
        "id": "kt2210-project-board", "name": "project board", "project_id": project,
        "trigger": {"type": "Manual"}, "actions": [], "safety": {}, "enabled": true,
        "steps": [{"name": "board", "step_type": {"type": "TaskBoard"},
                   "task_board": {"tag": "backlog", "operation": "add", "title": "Project card"}}],
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
    }))
    .unwrap();
    state
        .db
        .with_conn(move |conn| crate::db::workflows::insert_workflow(conn, &workflow))
        .await
        .unwrap();
    let run = launch_and_run(
        &state,
        &tokens,
        &agents,
        "kt2210-project-board",
        &[],
        Default::default(),
    )
    .await;
    assert_eq!(run.status, RunStatus::Success, "{:?}", run.step_results);
    assert_eq!(run.project_id.as_deref(), Some(project));
    assert_eq!(
        task_projects(&state, "Project card").await,
        vec![project.to_string()]
    );
}

/// Here, since the actions of a page are recorded by a hook of this layer.
#[test]
fn moves_and_toggles_are_trust_eligible_and_nothing_is_pre_approved() {
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    crate::core::default_todo::ensure_installed(&conn, "en").unwrap();
    let page_id = crate::core::default_todo::status(&conn)
        .unwrap()
        .page_id
        .unwrap();
    let states = crate::db::live_page_action_trusts::list_for_page(&conn, &page_id).unwrap();
    assert_eq!(states.len(), 6);
    for state in &states {
        let typed = matches!(state.action_ref.as_str(), "todo-add" | "todo-edit");
        assert_eq!(
            state.fingerprint.is_some(),
            !typed,
            "{}: {:?}",
            state.action_ref,
            state.refusal
        );
        assert!(
            state.trust.is_none() && !state.active,
            "{} pre-approved",
            state.action_ref
        );
    }
    let approved: i64 = conn
        .query_row("SELECT COUNT(*) FROM live_page_action_trusts", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(approved, 0);
}
