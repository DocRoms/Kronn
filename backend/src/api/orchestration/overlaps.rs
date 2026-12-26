//! KT-1772 — two open tasks that change the same files, told while both are at
//! work: the conflict otherwise shows at the second integration. Once per pair.

use super::{orchestrator_message, RoomLang};
use crate::core::{lane_git, scanner, worktree};
use crate::db::Database;
use crate::AppState;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const PERIOD: std::time::Duration = std::time::Duration::from_secs(5 * 60);
const FILES_SHOWN: usize = 10;

struct Lane {
    exec: String,
    task: String,
    room: String,
    branch: String,
    path: PathBuf,
}

pub fn start(state: AppState) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(PERIOD);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            if let Err(error) = sweep(&state.db).await {
                tracing::warn!("overlapping tasks not read: {error:#}");
            }
        }
    });
}

/// The lanes at work, grouped by repository and target, oldest first. An
/// escalated or interrupted task waits for a decision: it is not at work.
fn open_lanes(conn: &rusqlite::Connection) -> Result<Vec<Vec<Lane>>> {
    let mut statement = conn.prepare(
        "SELECT p.path, r.target_branch, e.id, 'KT-' || t.task_number, e.parent_discussion_id,
                w.canonical_path
           FROM task_executions e
           JOIN orchestration_runs r ON r.id = e.orchestration_run_id
           JOIN projects p ON p.id = r.project_id
           JOIN planning_tasks t ON t.id = e.task_id
           JOIN discussion_workspaces w ON w.task_execution_id = e.id
          WHERE e.status IN ('Working', 'AwaitingReview', 'Approved', 'ChangesRequested')
            AND r.target_branch IS NOT NULL AND w.canonical_path IS NOT NULL
          ORDER BY e.created_at, e.id",
    )?;
    let mut groups: BTreeMap<(String, String), Vec<Lane>> = BTreeMap::new();
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let branch: String = row.get(1)?;
        groups
            .entry((row.get(0)?, branch.clone()))
            .or_default()
            .push(Lane {
                branch,
                exec: row.get(2)?,
                task: row.get(3)?,
                room: row.get(4)?,
                path: scanner::resolve_host_path(&row.get::<_, String>(5)?),
            });
    }
    Ok(groups.into_values().filter(|g| g.len() > 1).collect())
}

/// What a lane changes: its commits since it left the target, and the files it
/// has not committed yet. `None` when git cannot say.
fn changed(lane: &Path, target: &str) -> Option<BTreeSet<String>> {
    let range = format!("refs/heads/{target}...HEAD");
    let committed = lane_git::git_output(
        lane,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "--no-ext-diff",
            "-z",
            &range,
            "--",
        ],
    )?;
    let pending = worktree::worktree_dirty_paths(lane).ok()?;
    Some(
        committed
            .split(|byte| *byte == 0)
            .filter(|path| !path.is_empty())
            .map(|path| String::from_utf8_lossy(path).into_owned())
            .chain(pending.into_iter().map(|file| file.path))
            .collect(),
    )
}

fn notice(lang: RoomLang, older: &Lane, newer: &Lane, files: &[String]) -> String {
    let (a, b, branch) = (&older.task, &newer.task, &newer.branch);
    let mut listed = files
        .iter()
        .take(FILES_SHOWN)
        .map(|path| format!("- {path:?}"))
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(more) = files.len().checked_sub(FILES_SHOWN).filter(|n| *n > 0) {
        listed.push_str(&format!("\n- … +{more}"));
    }
    lang.pick(
        format!("**Deux tâches modifient les mêmes fichiers** — {a} et {b} vont toutes deux dans {branch}. Intégrez-en une, puis demandez à l'autre de repartir de {branch} avant de livrer.\n\n{listed}"),
        format!("**Two tasks change the same files** — {a} and {b} both go to {branch}. Integrate one, then ask the other to merge {branch} before it delivers.\n\n{listed}"),
        format!("**Dos tareas modifican los mismos archivos** — {a} y {b} van a {branch}. Integre una y pida a la otra que incorpore {branch} antes de entregar.\n\n{listed}"),
        format!("**两个任务修改了相同的文件** — {a} 和 {b} 都将合并到 {branch}。请先集成其中一个，再让另一个合并 {branch} 后交付。\n\n{listed}"),
    )
}

/// Tell each principal once, in one message per room. The message id is the pair's.
fn tell(conn: &rusqlite::Connection, older: &Lane, newer: &Lane, files: &[String]) -> Result<bool> {
    let transaction = conn.unchecked_transaction()?;
    let mut told = false;
    for lane in [newer, older] {
        // One room for both: its message, posted first, names both principals.
        let id = message_id(older, newer, &lane.room);
        if message_exists(&transaction, &id)? {
            continue;
        }
        let room = crate::db::discussions::get_discussion(&transaction, &lane.room)?
            .context("the room of an open task vanished")?;
        let mut targets = Vec::new();
        for here in [newer, older]
            .iter()
            .filter(|other| other.room == lane.room)
        {
            let target = crate::db::orchestration::principal_notice_target(
                &transaction,
                &here.exec,
                room.agent.clone(),
            )?;
            if !targets.contains(&target) {
                targets.push(target);
            }
        }
        let text = notice(RoomLang::from_code(&room.language), older, newer, files);
        crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
            &transaction,
            &lane.room,
            &orchestrator_message(id, text),
            &targets,
            &[],
            None,
        )?;
        told = true;
    }
    transaction.commit()?;
    Ok(told)
}

fn message_id(older: &Lane, newer: &Lane, room: &str) -> String {
    format!("orch-overlap:{}:{}:{room}", older.exec, newer.exec)
}

fn message_exists(conn: &rusqlite::Connection, id: &str) -> Result<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)",
        [id],
        |row| row.get(0),
    )?)
}

/// Read every group of open lanes; the pairs told now.
pub async fn sweep(db: &Database) -> Result<usize> {
    let groups = db.with_read_conn(open_lanes).await?;
    let mut told = 0;
    for group in groups {
        let read = tokio::task::spawn_blocking(move || {
            let files: Vec<_> = group
                .iter()
                .map(|lane| changed(&lane.path, &lane.branch).unwrap_or_default())
                .collect();
            (group, files)
        });
        let (group, files) = read.await?;
        let mut pairs = Vec::new();
        for newer in 1..group.len() {
            for older in 0..newer {
                let shared: Vec<String> =
                    files[older].intersection(&files[newer]).cloned().collect();
                if !shared.is_empty() {
                    pairs.push((older, newer, shared));
                }
            }
        }
        if pairs.is_empty() {
            continue;
        }
        told += db
            .with_conn(move |conn| {
                let mut told = 0;
                for (older, newer, shared) in &pairs {
                    told += usize::from(tell(conn, &group[*older], &group[*newer], shared)?);
                }
                Ok(told)
            })
            .await?;
    }
    Ok(told)
}
