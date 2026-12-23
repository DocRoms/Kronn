//! In-memory execution state shared by persistence and status tests.
use crate::db::orchestration::{get_task_execution, launch_single_task, transition_execution};
use crate::models::{
    LaunchSingleTaskInput, OrchestrationActor, PlanningActorKind, TaskExecution,
    TaskExecutionStatus,
};
use rusqlite::{params, Connection};

pub(super) const DISC: &str = "disc-parent";

pub(super) fn setup() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    crate::db::migrations::run(&conn).unwrap();
    conn.execute(
        "INSERT OR IGNORE INTO projects (id, name, path, created_at, updated_at) \
         VALUES ('p1', 'P', '/p', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    // The principal room works in its campaigns' project (KT-2354: a room
    // runs workers only there, or where it holds a code grant).
    conn.execute(
        "INSERT OR IGNORE INTO discussions (id, title, project_id, created_at, updated_at) \
         VALUES (?1, 'D', 'p1', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        params![DISC],
    )
    .unwrap();
    conn
}

pub(super) fn seed_task(conn: &Connection, task_id: &str, number: i64) {
    conn.execute(
        "INSERT INTO planning_tasks (id, task_number, title, created_at, updated_at) \
         VALUES (?1, ?2, 'T', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        params![task_id, number],
    )
    .unwrap();
}

pub(super) fn backend_actor() -> OrchestrationActor {
    OrchestrationActor {
        kind: PlanningActorKind::Backend,
        id: Some("orchestrator".into()),
        session_id: None,
        source_message_id: None,
        token_declared: false,
    }
}

/// A `Working` execution on a worker room, with the recovery clocks armed by the
/// real transition path, for the KT-1247 silent-worker tests.
pub(super) fn working_execution(conn: &Connection, task: &str, number: i64) -> TaskExecution {
    seed_task(conn, task, number);
    let execution = launch_single_task(
        conn,
        &LaunchSingleTaskInput::new(task, DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    for to in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
    ] {
        transition_execution(
            conn,
            &execution.id,
            to,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
    }
    get_task_execution(conn, &execution.id).unwrap().unwrap()
}
