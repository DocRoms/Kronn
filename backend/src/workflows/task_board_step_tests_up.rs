use super::*;

fn conn() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    crate::db::migrations::run(&conn).unwrap();
    conn
}

fn run(
    conn: &Connection,
    operation: TaskBoardOperation,
    set: impl FnOnce(&mut BoardInput),
) -> Result<Value> {
    let mut input = BoardInput {
        tag: "todo".into(),
        operation,
        done_limit: 15,
        ..Default::default()
    };
    set(&mut input);
    apply(conn, &input, "wf-test")
}

/// `(title, column)` of the board's cards, markers left out.
fn board(conn: &Connection) -> Vec<(String, String)> {
    board_rows(conn, "todo", 15)
        .unwrap()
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
async fn discuss_creates_and_links_a_discussion_without_starting_an_agent() {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
    let task_id = state
        .db
        .with_conn(|conn| {
            let input = BoardInput {
                tag: "todo".into(),
                operation: TaskBoardOperation::Add,
                title: "Write the notes".into(),
                description: "From the meeting".into(),
                done_limit: 15,
                ..Default::default()
            };
            apply(conn, &input, "wf-test")?["id"]
                .as_str()
                .map(str::to_string)
                .ok_or_else(|| anyhow!("no task id"))
        })
        .await
        .expect("task");
    let step = WorkflowStep {
        name: "board".into(),
        step_type: crate::models::StepType::TaskBoard,
        task_board: Some(crate::models::TaskBoardConfig {
            tag: "todo".into(),
            operation: TaskBoardOperation::Discuss,
            task: task_id.clone(),
            ..Default::default()
        }),
        ..WorkflowStep::default()
    };

    let outcome = execute_task_board_step(
        &step,
        "wf-test",
        "run-test",
        None,
        &state,
        &TemplateContext::new(),
    )
    .await;
    assert_eq!(
        outcome.result.status,
        RunStatus::Success,
        "{}",
        outcome.result.output
    );

    let (discussion, linked, awaiting, running, jobs) = state
        .db
        .with_conn(move |conn| {
            let linked: Option<String> = conn.query_row(
                "SELECT discussion_id FROM planning_task_discussions WHERE task_id = ?1",
                [&task_id],
                |row| row.get(0),
            )?;
            let id = linked.clone().ok_or_else(|| anyhow!("task not linked"))?;
            let discussion = crate::db::discussions::get_discussion(conn, &id)?
                .ok_or_else(|| anyhow!("discussion missing"))?;
            let awaiting: bool = conn.query_row(
                "SELECT awaiting_agent FROM discussions WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )?;
            let running: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_dispatch_jobs \
                     WHERE discussion_id = ?1 AND status = 'Running')",
                [&id],
                |row| row.get(0),
            )?;
            let jobs: i64 = conn.query_row(
                "SELECT (SELECT COUNT(*) FROM agent_dispatch_jobs WHERE discussion_id = ?1) \
                          + (SELECT COUNT(*) FROM agent_resume_jobs WHERE discussion_id = ?1)",
                [&id],
                |row| row.get(0),
            )?;
            Ok((discussion, linked, awaiting, running, jobs))
        })
        .await
        .expect("read back");
    assert_eq!(linked.as_deref(), Some(discussion.id.as_str()));
    assert!(
        !discussion.messages.is_empty(),
        "the first message is stored"
    );
    assert!(discussion.messages[0].content.contains("Write the notes"));
    assert!(!awaiting, "no agent is owed a reply");
    assert!(!running, "no agent runs");
    assert_eq!(jobs, 0, "no agent job is created or queued");
}

// KT-2210 — TaskBoard in a project workflow.

const PROJECT: &str = "kt2210-project";
const PLANNED: &str = "kt2210-planned";
const READ_ONLY: &str = "kt2210-read-only";
const OTHER: &str = "kt2210-other";
const WORKFLOW: &str = "wf-kt2210";

async fn project_state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().expect("db"));
    let config = std::sync::Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
    for project in [PROJECT, PLANNED, READ_ONLY, OTHER] {
        crate::api::other_projects_fixture::register_project(
            &state,
            project,
            project,
            &format!("/tmp/{project}"),
            json!({}),
        )
        .await;
    }
    state
}

fn project_workflow() -> crate::models::Workflow {
    serde_json::from_value(json!({
        "id": WORKFLOW, "name": "project board", "project_id": PROJECT,
        "trigger": {"type": "Manual"}, "steps": [], "actions": [], "safety": {}, "enabled": true,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z"
    }))
    .unwrap()
}

fn workflow_run(id: &str, project: Option<&str>) -> crate::models::WorkflowRun {
    crate::models::WorkflowRun {
        workflow_revision: None,
        id: id.into(),
        workflow_id: WORKFLOW.into(),
        status: RunStatus::Running,
        trigger_context: None,
        step_results: vec![],
        tokens_used: 0,
        shadow_tokens_used: 0,
        workspace_path: None,
        started_at: chrono::Utc::now(),
        finished_at: None,
        run_type: "linear".into(),
        batch_total: 0,
        batch_completed: 0,
        batch_failed: 0,
        batch_no_response: 0,
        batch_name: None,
        parent_run_id: None,
        state: Default::default(),
        produced_branches: vec![],
        concurrency_key: None,
        triggered_by_run_id: None,
        relaunched_from_run_id: None,
        relaunched_as_run_id: None,
        project_id: project.map(str::to_string),
        outcome: None,
        parent_workflow_id: None,
        parent_workflow_name: None,
        parent_run_started_at: None,
    }
}

fn board_step(operation: TaskBoardOperation, task: &str, title: &str) -> WorkflowStep {
    WorkflowStep {
        name: "board".into(),
        step_type: crate::models::StepType::TaskBoard,
        task_board: Some(TaskBoardConfig {
            tag: "todo".into(),
            operation,
            task: task.into(),
            title: title.into(),
            ..Default::default()
        }),
        ..WorkflowStep::default()
    }
}

/// The step's `data` (`tag`, `task`, `counts`, `rows`), or its error.
async fn run_board(
    state: &AppState,
    run_id: &str,
    project: Option<&str>,
    step: WorkflowStep,
) -> std::result::Result<Value, String> {
    let outcome = execute_task_board_step(
        &step,
        WORKFLOW,
        run_id,
        project,
        state,
        &TemplateContext::new(),
    )
    .await;
    match outcome.result.status {
        RunStatus::Success => Ok(
            crate::workflows::step_output_format::parse_envelope_for_test(&outcome.result.output)
                ["data"]
                .clone(),
        ),
        _ => Err(outcome.result.output),
    }
}

fn row_titles(data: &Value) -> Vec<String> {
    let mut titles: Vec<String> = data["rows"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|row| row["title"].as_str().map(str::to_string))
        .collect();
    titles.sort();
    titles
}

async fn tagged_task(state: &AppState, title: &str, projects: &[&str]) -> String {
    let request = CreatePlanningTaskRequest {
        title: title.into(),
        discussion_id: None,
        idempotency_key: None,
        description: String::new(),
        status: PlanningTaskStatus::Todo,
        priority: Default::default(),
        parent_id: None,
        project_ids: projects.iter().map(|p| p.to_string()).collect(),
        tags: vec!["todo".into()],
        definition_of_done: vec![],
        links: vec![],
        actor: Default::default(),
    };
    state
        .db
        .with_conn(move |conn| crate::db::planning::create_task(conn, &request))
        .await
        .unwrap()
        .summary
        .reference
}

async fn task_summary(state: &AppState, id: &str) -> crate::models::PlanningTaskSummary {
    let id = id.to_string();
    state
        .db
        .with_read_conn(move |conn| {
            let id = crate::db::planning::lookup_task_id(conn, &id)?.unwrap();
            Ok(crate::db::planning::get_task(conn, &id)?.unwrap().summary)
        })
        .await
        .unwrap()
}

/// The reported flow: `add`, `discuss`, an Agent step joins the room by a
/// templated `room_id`, and the room's agent may update the task.
#[tokio::test]
async fn project_board_add_discuss_room_join_and_the_room_agent_updates_the_task() {
    let state = project_state().await;
    let (workflow, run) = (
        project_workflow(),
        workflow_run("run-kt2210", Some(PROJECT)),
    );
    let (wf_row, run_row) = (workflow.clone(), run.clone());
    state
        .db
        .with_conn(move |conn| {
            crate::db::workflows::insert_workflow(conn, &wf_row)?;
            crate::db::workflows::insert_run(conn, &run_row)?;
            Ok(())
        })
        .await
        .unwrap();

    // add: the task is created in the run's project.
    let added = run_board(
        &state,
        &run.id,
        Some(PROJECT),
        board_step(TaskBoardOperation::Add, "", "Project task"),
    )
    .await
    .expect("add");
    let task_id = added["task"]["id"].as_str().unwrap().to_string();
    let task = task_summary(&state, &task_id).await;
    assert_eq!(task.project_ids, vec![PROJECT.to_string()]);
    assert_eq!(row_titles(&added), vec!["Project task"]);

    // discuss: the room opens in the run's project.
    let discussed = run_board(
        &state,
        &run.id,
        Some(PROJECT),
        board_step(TaskBoardOperation::Discuss, &task_id, ""),
    )
    .await
    .expect("discuss");
    let room = discussed["task"]["discussion_id"]
        .as_str()
        .unwrap()
        .to_string();
    let room_for_db = room.clone();
    let room_project: Option<String> = state
        .db
        .with_read_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT project_id FROM discussions WHERE id = ?1",
                [&room_for_db],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(room_project.as_deref(), Some(PROJECT));

    // An Agent step joins that room by its templated `room_id`.
    let mut context = TemplateContext::new();
    context.set("room", &room);
    let agent_step = WorkflowStep {
        name: "agent".into(),
        step_type: crate::models::StepType::Agent,
        agent: crate::models::AgentType::Ollama,
        room_id: Some("{{room}}".into()),
        ..WorkflowStep::default()
    };
    let activation = crate::workflows::step_room::activate(
        &state.workflow_step_rooms,
        &state.db,
        &run.id,
        Some(PROJECT),
        &agent_step,
        &context,
    )
    .await
    .expect("the Agent step's room is accepted")
    .expect("the Agent step joins the room");
    assert_eq!(activation.context().discussion_id, room);
    let session_id = activation
        .member()
        .expect("the Agent step is a member of the room")
        .session_id
        .clone();

    // The room's agent token: bound to the room's project, it may change the
    // task, and not a personal one (read-only to every agent).
    use crate::core::bridge_token as bridge;
    let personal = tagged_task(&state, "Personal task", &[]).await;
    let guard = bridge::mint(bridge::BridgeScope {
        discussion_ids: vec![room.clone()],
        room_grant_discussions: vec![room.clone()],
        ..Default::default()
    })
    .unwrap();
    let grant = bridge::lookup(guard.value()).unwrap();
    let resolver = grant.clone();
    let binding = state
        .db
        .with_read_conn(move |conn| bridge::resolve_grant_project(conn, &resolver))
        .await
        .unwrap();
    assert_eq!(binding, bridge::ScopeBinding::Bound(Some(PROJECT.into())));

    // The room's agent sends `PATCH /api/planning/tasks/{id}` with its token:
    // the bridge gate admits it (and stamps the actor as an agent), then the
    // planning handler writes it. Its tags are the board row's, which leave
    // the board tag out: the task stays on its board.
    let row = added["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == task_id.as_str())
        .unwrap()
        .clone();
    let mut tags = row["tags"].as_array().unwrap().clone();
    tags.push(json!("reviewed"));
    let route = bridge::route_for("PATCH", "/api/planning/tasks/{id}").unwrap();
    let patch = |task: &str| {
        crate::core::bridge_admit::admit(
            &state.db,
            grant.clone(),
            route,
            vec![("id".into(), task.into())],
            None,
            Some(json!({
                "title": "Updated by the room's agent",
                "tags": tags,
                "actor": {"kind": "human", "id": "Ollama", "session_id": session_id},
            })),
        )
    };
    assert!(
        patch(&personal).await.is_err(),
        "a personal task stays read-only"
    );
    let admitted = patch(&task_id)
        .await
        .unwrap_or_else(|denied| panic!("the room's agent is refused: {}", denied.message));
    let request: UpdatePlanningTaskRequest =
        serde_json::from_value(admitted.body.expect("a body")).unwrap();
    assert_eq!(request.actor.kind, PlanningActorKind::Agent);
    let axum::Json(response) = crate::api::planning::update_task(
        axum::extract::State(state.clone()),
        axum::extract::Path(task_id.clone()),
        axum::Json(request),
    )
    .await;
    assert!(response.success, "{:?}", response.error);
    let updated = response.data.unwrap();
    assert_eq!(updated.summary.title, "Updated by the room's agent");
    let mut stored_tags = updated.summary.tags.clone();
    stored_tags.sort();
    assert_eq!(
        stored_tags,
        vec!["reviewed", "todo"],
        "the board tag is kept"
    );
    let read = run_board(
        &state,
        &run.id,
        Some(PROJECT),
        board_step(TaskBoardOperation::Read, "", ""),
    )
    .await
    .unwrap();
    assert_eq!(row_titles(&read), vec!["Updated by the room's agent"]);
}

/// A project run reads and changes the tasks of its project and of the
/// projects its « Accès » lets it plan in, nothing else; a project-less run
/// only project-less tasks.
#[tokio::test]
async fn a_board_acts_only_in_its_projects_or_on_personal_tasks() {
    let state = project_state().await;
    let (workflow, run) = (
        project_workflow(),
        workflow_run("run-scoped", Some(PROJECT)),
    );
    let (wf_row, run_row) = (workflow.clone(), run.clone());
    state
        .db
        .with_conn(move |conn| {
            use crate::models::discussion_scope::ScopeAccess;
            crate::db::workflows::insert_workflow(conn, &wf_row)?;
            crate::db::discussion_scope::set_workflow_scope(
                conn,
                WORKFLOW,
                &[
                    (PLANNED.into(), ScopeAccess::Plan),
                    (READ_ONLY.into(), ScopeAccess::Read),
                ],
                None,
                "human",
            )?;
            crate::db::workflows::insert_run(conn, &run_row)?;
            crate::workflows::run_pins::pin_or_load(conn, &wf_row, &run_row)?
                .map_err(|reason| anyhow!(reason))?;
            Ok(())
        })
        .await
        .unwrap();
    let run_id = run.id.clone();
    let projects = state
        .db
        .with_read_conn(move |conn| board_projects(conn, &run_id, Some(PROJECT)))
        .await
        .unwrap();
    assert_eq!(projects, vec![PLANNED.to_string(), PROJECT.to_string()]);

    let own = tagged_task(&state, "own", &[PROJECT]).await;
    let planned = tagged_task(&state, "planned", &[PLANNED]).await;
    let read_only = tagged_task(&state, "read-only", &[READ_ONLY]).await;
    let other = tagged_task(&state, "other", &[OTHER]).await;
    let shared = tagged_task(&state, "shared-with-other", &[PROJECT, OTHER]).await;
    let personal = tagged_task(&state, "personal", &[]).await;

    let read = run_board(
        &state,
        &run.id,
        Some(PROJECT),
        board_step(TaskBoardOperation::Read, "", ""),
    )
    .await
    .unwrap();
    assert_eq!(row_titles(&read), vec!["own", "planned"]);
    for allowed in [&own, &planned] {
        run_board(
            &state,
            &run.id,
            Some(PROJECT),
            board_step(TaskBoardOperation::Toggle, allowed, ""),
        )
        .await
        .unwrap_or_else(|error| panic!("{allowed}: {error}"));
    }
    for refused in [&read_only, &other, &shared, &personal] {
        for operation in [
            TaskBoardOperation::Toggle,
            TaskBoardOperation::Move,
            TaskBoardOperation::Edit,
            TaskBoardOperation::Discuss,
        ] {
            let mut step = board_step(operation, refused, "renamed");
            if let Some(board) = step.task_board.as_mut() {
                board.column = column_marker("in_progress");
                board.before = column_marker("in_progress");
            }
            let error = run_board(&state, &run.id, Some(PROJECT), step)
                .await
                .expect_err("outside the board's projects");
            assert!(error.contains("not on the board"), "{error}");
        }
        let task = task_summary(&state, refused).await;
        assert_eq!(task.status, PlanningTaskStatus::Todo);
        assert!(task.discussion_ids.is_empty());
        assert_ne!(task.title, "renamed");
    }

    // A project-less run: the personal list only.
    let read = run_board(
        &state,
        "run-personal",
        None,
        board_step(TaskBoardOperation::Read, "", ""),
    )
    .await
    .unwrap();
    assert_eq!(row_titles(&read), vec!["personal"]);
    assert!(run_board(
        &state,
        "run-personal",
        None,
        board_step(TaskBoardOperation::Toggle, &other, ""),
    )
    .await
    .is_err());
    run_board(
        &state,
        "run-personal",
        None,
        board_step(TaskBoardOperation::Toggle, &personal, ""),
    )
    .await
    .unwrap();
}
