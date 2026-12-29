//! KT-2243 — a task is removed by archiving it: it leaves the default lists,
//! stays under the Archived filter, keeps its relations, can be restored, and
//! is never archived while one of its executions runs.
use super::*;
use crate::db::migrations;

fn connection() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrations::run(&connection).unwrap();
    connection
}

fn request(title: &str, status: PlanningTaskStatus) -> CreatePlanningTaskRequest {
    CreatePlanningTaskRequest {
        title: title.into(),
        discussion_id: None,
        idempotency_key: None,
        description: String::new(),
        status,
        priority: PlanningTaskPriority::Normal,
        parent_id: None,
        project_ids: Vec::new(),
        tags: Vec::new(),
        definition_of_done: Vec::new(),
        links: Vec::new(),
        actor: PlanningActor::default(),
    }
}

fn create(conn: &Connection, title: &str, status: PlanningTaskStatus) -> PlanningTaskDetail {
    create_task(conn, &request(title, status)).unwrap()
}

fn set_status(status: PlanningTaskStatus) -> UpdatePlanningTaskRequest {
    UpdatePlanningTaskRequest {
        pinned: None,
        title: None,
        description: None,
        status: Some(status),
        priority: None,
        parent_id: None,
        blocked_reason: None,
        rank: None,
        project_ids: None,
        tags: None,
        add_tags: None,
        remove_tags: None,
        add_definition_of_done: None,
        definition_of_done: None,
        links: None,
        actor: PlanningActor::default(),
    }
}

fn default_list(conn: &Connection) -> Vec<String> {
    list_tasks(conn, &PlanningTaskListQuery::default())
        .unwrap()
        .items
        .into_iter()
        .map(|task| task.id)
        .collect()
}

fn archived_list(conn: &Connection) -> Vec<String> {
    list_tasks(
        conn,
        &PlanningTaskListQuery {
            status: Some(PlanningTaskStatus::Archived),
            ..PlanningTaskListQuery::default()
        },
    )
    .unwrap()
    .items
    .into_iter()
    .map(|task| task.id)
    .collect()
}

fn seed_execution(conn: &Connection, task_id: &str, id: &str, status: &str) {
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT OR IGNORE INTO discussions (id, title, created_at, updated_at)
         VALUES ('d-archive', 'Plan', ?1, ?1)",
        [&now],
    )
    .unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO orchestration_runs
             (id, kind, discussion_id, max_review_rounds, max_concurrent_executions,
              integration_strategy, validation_json, status, created_at, updated_at)
         VALUES ('run-archive', 'single_task', 'd-archive', 3, 1, 'two_phase_ff_only', '[]',
                 'active', ?1, ?1)",
        [&now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_executions
             (id, orchestration_run_id, task_id, parent_discussion_id, status,
              review_rounds, max_review_rounds, attempt_no, created_at, updated_at)
         VALUES (?1, 'run-archive', ?2, 'd-archive', ?3, 0, 3, 0, ?4, ?4)",
        params![id, task_id, status, now],
    )
    .unwrap();
}

/// The `previous_status` the archive event recorded, if any.
fn recorded_previous_status(task: &PlanningTaskDetail) -> Option<String> {
    task.events
        .iter()
        .find(|event| {
            event.action == "updated"
                && event.changes.get("status").and_then(|v| v.as_str()) == Some("archived")
        })
        .and_then(|event| event.changes.get("previous_status"))
        .and_then(|value| value.as_str())
        .map(str::to_string)
}

#[test]
fn an_archived_task_leaves_the_default_list_and_is_restored_from_the_archived_filter() {
    let conn = connection();
    let parent = create(&conn, "Parent", PlanningTaskStatus::Blocked);
    let blocker = create(&conn, "Blocker", PlanningTaskStatus::Todo);
    let child = create_task(
        &conn,
        &CreatePlanningTaskRequest {
            parent_id: Some(parent.summary.id.clone()),
            ..request("Child", PlanningTaskStatus::Todo)
        },
    )
    .unwrap();
    add_blocker(
        &conn,
        &parent.summary.id,
        &AddPlanningBlockerRequest {
            blocker_task_id: blocker.summary.id.clone(),
            actor: PlanningActor::default(),
        },
    )
    .unwrap();
    let events_before = get_task(&conn, &parent.summary.id)
        .unwrap()
        .unwrap()
        .events
        .len();

    let archived = update_task(
        &conn,
        &parent.summary.id,
        &set_status(PlanningTaskStatus::Archived),
    )
    .unwrap();

    assert_eq!(archived.summary.status, PlanningTaskStatus::Archived);
    assert!(!default_list(&conn).contains(&parent.summary.id));
    assert_eq!(archived_list(&conn), vec![parent.summary.id.clone()]);
    // Its relations and its history are kept untouched.
    assert_eq!(archived.subtasks.len(), 1);
    assert_eq!(archived.subtasks[0].id, child.summary.id);
    assert_eq!(archived.blockers.len(), 1);
    assert_eq!(archived.blockers[0].id, blocker.summary.id);
    assert_eq!(archived.events.len(), events_before + 1);
    // The event says what « Restore » brings it back to.
    assert_eq!(
        recorded_previous_status(&archived).as_deref(),
        Some("blocked")
    );

    let restored = update_task(
        &conn,
        &parent.summary.id,
        &set_status(PlanningTaskStatus::Blocked),
    )
    .unwrap();
    assert_eq!(restored.summary.status, PlanningTaskStatus::Blocked);
    assert!(default_list(&conn).contains(&parent.summary.id));
    assert!(archived_list(&conn).is_empty());
}

#[test]
fn archiving_an_archived_task_again_records_no_previous_status() {
    let conn = connection();
    let task = create(&conn, "Twice", PlanningTaskStatus::Archived);
    let again = update_task(
        &conn,
        &task.summary.id,
        &set_status(PlanningTaskStatus::Archived),
    )
    .unwrap();
    assert_eq!(recorded_previous_status(&again), None);
}

#[test]
fn a_task_with_a_running_execution_cannot_be_archived_and_says_why() {
    let conn = connection();
    let task = create(&conn, "Running", PlanningTaskStatus::InProgress);
    seed_execution(&conn, &task.summary.id, "exec-old", "Done");
    seed_execution(&conn, &task.summary.id, "exec-live", "Working");

    let error = update_task(
        &conn,
        &task.summary.id,
        &set_status(PlanningTaskStatus::Archived),
    )
    .unwrap_err()
    .to_string();

    assert!(error.contains(&task.summary.reference), "{error}");
    assert!(error.contains("cannot be archived"), "{error}");
    assert!(error.contains("exec-live"), "{error}");
    assert!(error.contains("Working"), "{error}");
    let unchanged = get_task(&conn, &task.summary.id).unwrap().unwrap();
    assert_eq!(unchanged.summary.status, PlanningTaskStatus::InProgress);
    assert_eq!(
        unchanged.events.len(),
        task.events.len(),
        "nothing journalled"
    );

    // Another status write is not this guard's business.
    update_task(
        &conn,
        &task.summary.id,
        &set_status(PlanningTaskStatus::Blocked),
    )
    .unwrap();

    // Once the execution is over, the task archives.
    conn.execute(
        "UPDATE task_executions SET status = 'Cancelled' WHERE id = 'exec-live'",
        [],
    )
    .unwrap();
    let archived = update_task(
        &conn,
        &task.summary.id,
        &set_status(PlanningTaskStatus::Archived),
    )
    .unwrap();
    assert_eq!(archived.summary.status, PlanningTaskStatus::Archived);
}

#[test]
fn every_non_terminal_execution_status_blocks_archiving() {
    let conn = connection();
    for (index, status) in ["Pending", "AwaitingReview", "Interrupted"]
        .into_iter()
        .enumerate()
    {
        let task = create(&conn, status, PlanningTaskStatus::Todo);
        seed_execution(&conn, &task.summary.id, &format!("exec-{index}"), status);
        assert_eq!(
            live_execution_of_task(&conn, &task.summary.id).unwrap(),
            Some((format!("exec-{index}"), status.to_string()))
        );
        assert!(update_task(
            &conn,
            &task.summary.id,
            &set_status(PlanningTaskStatus::Archived)
        )
        .is_err());
    }
    for status in ["Done", "Failed", "Cancelled"] {
        let task = create(&conn, status, PlanningTaskStatus::Todo);
        seed_execution(&conn, &task.summary.id, &format!("exec-{status}"), status);
        assert_eq!(
            live_execution_of_task(&conn, &task.summary.id).unwrap(),
            None
        );
        update_task(
            &conn,
            &task.summary.id,
            &set_status(PlanningTaskStatus::Archived),
        )
        .unwrap();
    }
}
