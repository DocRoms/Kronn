//! KT-2096 — a project's hard delete first stops the work that uses its folder.

use crate::api::audit::docs_write::DocsWriteLease;
use crate::core::closing_projects::ClosingProject;
use crate::AppState;
use axum::extract::{Path, State};
use axum::Json;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::Duration;

/// How long a stopped agent or command has to end before the delete refuses.
const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// A project whose work has ended. Nothing new starts in it, no audit writes in
/// it, for as long as this lives.
pub(super) struct StoppedProject {
    _closing: ClosingProject,
    _docs: DocsWriteLease,
}

impl std::fmt::Debug for StoppedProject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self._closing.fmt(f)
    }
}

struct ProjectWork {
    runs: Vec<String>,
    /// Each unfinished execution, with its worker's room.
    executions: Vec<(String, Option<String>)>,
}

/// The unfinished workflow runs of the project, and the unfinished task
/// executions that one of its rooms leads or that work in its repository.
fn unfinished_work(conn: &rusqlite::Connection, project_id: &str) -> rusqlite::Result<ProjectWork> {
    Ok(ProjectWork {
        runs: conn
            .prepare(
                "SELECT r.id FROM workflow_runs r LEFT JOIN workflows w ON w.id = r.workflow_id
                  WHERE COALESCE(r.project_id, w.project_id) = ?1
                    AND r.status IN ('Pending', 'Running', 'WaitingApproval', 'WaitingQuota')
                  ORDER BY r.started_at, r.id",
            )?
            .query_map([project_id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?,
        executions: conn
            .prepare(
                "SELECT te.id, te.sub_discussion_id FROM task_executions te
                   JOIN orchestration_runs r ON r.id = te.orchestration_run_id
                   LEFT JOIN discussions lead ON lead.id = te.parent_discussion_id
                   LEFT JOIN discussions worker ON worker.id = te.sub_discussion_id
                  WHERE ?1 IN (r.project_id, lead.project_id, worker.project_id)
                    AND te.status NOT IN ('Done', 'Failed', 'Cancelled')
                  ORDER BY te.id",
            )?
            .query_map([project_id], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?,
    })
}

/// Cancels the replies and the resume jobs of the project's discussions and of
/// the rooms its workers have, wherever those are filed, and returns the keys
/// their processes are registered under.
fn cancel_discussion_work(
    conn: &rusqlite::Connection,
    project_id: &str,
    worker_rooms: &BTreeSet<String>,
) -> anyhow::Result<Vec<String>> {
    let transaction = conn.unchecked_transaction()?;
    let mut rooms: BTreeSet<String> = transaction
        .prepare(
            "SELECT id FROM discussions WHERE project_id = ?1
             UNION SELECT te.sub_discussion_id FROM task_executions te
               JOIN orchestration_runs r ON r.id = te.orchestration_run_id
              WHERE r.project_id = ?1 AND te.sub_discussion_id IS NOT NULL",
        )?
        .query_map([project_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    rooms.extend(worker_rooms.iter().cloned());
    let mut keys = Vec::new();
    for room in rooms {
        let of_room = crate::api::discussions::crud::discussion_cancel_keys(&transaction, &room)?;
        // A dispatch whose agent has ended still stops what that agent started.
        keys.extend(
            of_room
                .iter()
                .map(|key| crate::api::orchestration::dispatch_settling_key(key)),
        );
        keys.extend(of_room);
        keys.push(crate::api::discussions::messaging::debate_cancel_key(&room));
        crate::db::agent_jobs::cancel_for_discussion(&transaction, &room)?;
        // One call settles one reply.
        while crate::db::agent_dispatch::cancel_for_discussion(&transaction, &room)? > 0 {}
    }
    transaction.commit()?;
    Ok(keys)
}

/// Signals what is registered under one of `keys`; whether any is left.
fn signal_registered(state: &AppState, keys: &[String]) -> bool {
    let tokens = state
        .cancel_registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let runtimes = state
        .agent_runtime_registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut left = false;
    for key in keys {
        if let Some(token) = tokens.get(key) {
            token.cancel();
            left = true;
        }
        left |= runtimes.contains_key(key);
    }
    left
}

/// Every run that executes now or has a shadow running, whatever its row says:
/// a cancelled run is settled before its agent has ended.
fn executing_runs(state: &AppState) -> BTreeSet<String> {
    let shadows = state
        .cancel_registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let runtimes = state
        .agent_runtime_registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let shadows = shadows
        .keys()
        .filter_map(|key| crate::workflows::shadow::run_of_registry_key(key));
    runtimes
        .keys()
        .filter_map(|key| key.strip_prefix(crate::workflows::runner::EXECUTING_PREFIX))
        .chain(shadows)
        .map(str::to_string)
        .collect()
}

/// Whether one of `runs` is a run of the project, or descends from one.
fn any_of_project(
    conn: &rusqlite::Connection,
    project_id: &str,
    runs: &BTreeSet<String>,
) -> anyhow::Result<bool> {
    if runs.is_empty() {
        return Ok(false);
    }
    Ok(conn.query_row(
        "WITH RECURSIVE tree(id) AS (
             SELECT r.id FROM workflow_runs r LEFT JOIN workflows w ON w.id = r.workflow_id
              WHERE COALESCE(r.project_id, w.project_id) = ?1
             UNION
             SELECT r.id FROM workflow_runs r JOIN tree ON r.parent_run_id = tree.id)
         SELECT EXISTS (SELECT 1 FROM tree
                         WHERE id IN (SELECT value FROM json_each(?2)))",
        rusqlite::params![project_id, serde_json::to_string(runs)?],
        |row| row.get(0),
    )?)
}

/// Closes the project to any new work, stops every workflow run, task
/// execution, reply and resume job of it, and waits for their processes. An
/// `Err` says why the folder must stay: something could not be stopped, or has
/// not ended yet; the project is then open again.
pub(super) async fn stop_project_work(
    state: &AppState,
    project_id: &str,
    folders: Vec<PathBuf>,
) -> Result<StoppedProject, String> {
    stop_project_work_within(state, project_id, folders, STOP_TIMEOUT).await
}

pub(super) async fn stop_project_work_within(
    state: &AppState,
    project_id: &str,
    folders: Vec<PathBuf>,
    timeout: Duration,
) -> Result<StoppedProject, String> {
    let closing = ClosingProject::close(project_id, folders)
        .ok_or("This project is already being deleted.")?;
    let docs = DocsWriteLease::acquire(state, project_id).await?;
    let deadline = tokio::time::Instant::now() + timeout;
    let mut worker_rooms = BTreeSet::new();
    // Read again on every turn: what was starting when the project closed may
    // have been recorded since.
    while stop_once(state, project_id, &mut worker_rooms).await? {
        if tokio::time::Instant::now() >= deadline {
            return Err(
                "An agent or a command of this project is still stopping: nothing was deleted. \
                 Retry in a moment."
                    .into(),
            );
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok(StoppedProject {
        _closing: closing,
        _docs: docs,
    })
}

/// Tells everything of the project to stop; whether something is still there.
async fn stop_once(
    state: &AppState,
    project_id: &str,
    worker_rooms: &mut BTreeSet<String>,
) -> Result<bool, String> {
    let unread =
        |error: anyhow::Error| format!("The work of this project cannot be stopped: {error}");
    let id = project_id.to_string();
    let work = state
        .db
        .with_conn(move |conn| Ok(unfinished_work(conn, &id)?))
        .await
        .map_err(unread)?;
    for run in &work.runs {
        crate::workflows::cancellation::cancel_run_tree(
            state,
            run,
            crate::workflows::cancellation::CancellationScope::RunTree,
            "project_deleted",
        )
        .await
        .map_err(unread)?;
    }
    for (execution, room) in work.executions {
        worker_rooms.extend(room);
        let Json(reply) = crate::api::orchestration::cancel_execution(
            State(state.clone()),
            Path(execution),
            Json(crate::api::orchestration::CancelExecutionRequest {
                reason: "its project is being deleted with its folder".into(),
                cleanup_policy: None,
            }),
        )
        .await;
        if !reply.success {
            let error = reply.error.unwrap_or_default();
            return Err(format!(
                "A task execution of this project cannot be stopped, nothing was deleted: {error}"
            ));
        }
    }
    // The rows are settled first: a reply that registers later finds itself
    // cancelled. A token stays registered until its process has ended.
    let (id, rooms) = (project_id.to_string(), worker_rooms.clone());
    let keys = state
        .db
        .with_conn(move |conn| cancel_discussion_work(conn, &id, &rooms))
        .await
        .map_err(unread)?;
    if signal_registered(state, &keys) {
        return Ok(true);
    }
    let (id, runs) = (project_id.to_string(), executing_runs(state));
    state
        .db
        .with_read_conn(move |conn| any_of_project(conn, &id, &runs))
        .await
        .map_err(unread)
}
