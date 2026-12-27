//! KT-1197. What Kronn created in a repository and no record names any more: a
//! checkout under `.kronn/worktrees`, a branch it named. The periodic sweep
//! removes one that holds nothing, once unused for [`GRACE`]. Nobody confirms
//! it, so any doubt keeps: an age or a record that cannot be read, an ignored
//! file nothing regenerates, a checkout inside another. What stays is listed in
//! the Git inventory. Lanes on another branch are never taken: an agent or the
//! user made them.

use crate::core::{disk_usage, lane_git, worktree};
use crate::db::discussion_workspaces::{any_is_in_folder, column, folder_is_occupied};
use crate::db::Database;
use crate::workflows::workspace::{self, InterruptedCheckout};
use rusqlite::Connection;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long something without an owner stays before the sweep may take it.
pub(crate) const GRACE: Duration = Duration::from_secs(7 * 24 * 3600);
const BACKUP_REFS: &str = "refs/kronn-backup/";

/// Whether `branch` is a name Kronn writes for a task (`kronn/task/<ref>-<id>`)
/// or a run (`kronn/<workflow>/<id>`), `<id>` being the first eight characters
/// of its own. Anybody may name a branch `kronn/notes`, or `kronn/release/` and
/// a date: an id of digits alone is not taken for one.
pub(crate) fn is_generated(branch: &str) -> bool {
    let Some((space, name)) = branch
        .strip_prefix("kronn/")
        .and_then(|rest| rest.split_once('/'))
    else {
        return false;
    };
    let (label, id) = match space {
        "task" => name.rsplit_once('-').unwrap_or_default(),
        _ => (space, name),
    };
    !label.is_empty()
        && !label.contains('/')
        && id.len() == 8
        && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && id.bytes().any(|b| b.is_ascii_alphabetic())
}

/// A local branch under `kronn/`, or a backup Kronn wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitRef {
    /// `kronn/task/…`, or the full name of a backup.
    pub name: String,
    pub backup: bool,
    pub sha: String,
    /// Unix seconds of its last commit.
    pub committed_at: i64,
    /// Whether the default branch, local or fetched, holds its commit.
    pub merged: bool,
}

fn read(repo: &Path, args: &[&str]) -> Option<String> {
    let mut command = lane_git::git(repo).ok()?;
    command.args(args).current_dir(repo);
    let timeout = lane_git::snapshot::judge_timeout();
    match crate::core::cmd::run_bounded_output(&mut command, &[], timeout).ok()? {
        crate::core::cmd::BoundedOutput::Exited(output) if output.status.success() => {
            Some(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        _ => None,
    }
}

/// Kronn's branches and backups in `repo`; `None` when git does not answer.
pub(crate) fn kronn_refs(repo: &Path) -> Option<Vec<GitRef>> {
    const SPACES: [&str; 2] = ["refs/heads/kronn/", BACKUP_REFS];
    // By name and commit: a branch that moves between the two reads is not merged.
    let mut merged = HashSet::new();
    for base in lane_git::default_branch_refs(repo) {
        let only = format!("--merged={base}");
        let mut args = vec!["for-each-ref", "--format=%(objectname) %(refname)", &only];
        args.extend(SPACES);
        merged.extend(read(repo, &args)?.lines().map(str::to_owned));
    }
    let mut args = vec![
        "for-each-ref",
        "--format=%(objectname) %(committerdate:unix) %(refname) %(symref)",
    ];
    args.extend(SPACES);
    let listed = read(repo, &args)?;
    let parsed = listed.lines().filter_map(|line| {
        let mut parts = line.split(' ');
        let (sha, at, full) = (parts.next()?, parts.next()?, parts.next()?);
        // Another name of a branch is not a branch.
        if parts.next().is_some_and(|target| !target.is_empty()) {
            return None;
        }
        Some(GitRef {
            name: full.strip_prefix("refs/heads/").unwrap_or(full).to_owned(),
            backup: full.starts_with(BACKUP_REFS),
            sha: sha.to_owned(),
            committed_at: at.parse().unwrap_or(0),
            merged: merged.contains(&format!("{sha} {full}")),
        })
    });
    Some(parsed.collect())
}

/// Whether anything, finished or not, records this folder or one inside it.
fn folder_is_recorded(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    let past = column(
        conn,
        "SELECT workspace_path FROM discussion_workspaces WHERE workspace_path IS NOT NULL
         UNION SELECT canonical_path FROM discussion_workspaces WHERE canonical_path IS NOT NULL
         UNION SELECT workspace_path FROM workflow_runs WHERE workspace_path IS NOT NULL
         UNION SELECT checkout_json FROM step_shadow_runs WHERE checkout_json IS NOT NULL",
    )?;
    Ok(folder_is_occupied(conn, name)? || any_is_in_folder(&past, name))
}

/// Whether something that may still go on names this branch.
fn branch_is_recorded(conn: &Connection, branch: &str) -> rusqlite::Result<bool> {
    let named = column(
        conn,
        "SELECT worktree_branch FROM discussions WHERE worktree_branch IS NOT NULL
         UNION SELECT test_mode_restore_branch FROM discussions
                WHERE test_mode_restore_branch IS NOT NULL
         UNION SELECT dw.branch FROM discussion_workspaces dw
                 LEFT JOIN task_executions te ON te.id = dw.task_execution_id
                WHERE dw.state <> 'detached' OR te.status NOT IN ('Done', 'Cancelled')
         UNION SELECT child_branch FROM task_executions
                WHERE child_branch IS NOT NULL AND status NOT IN ('Done', 'Cancelled')
         UNION SELECT target_branch FROM orchestration_runs
                WHERE target_branch IS NOT NULL AND status = 'active'
         UNION SELECT branch FROM discussion_workspace_history_leases WHERE released_at IS NULL
         UNION SELECT awaiting_merge_branch FROM planning_tasks
                WHERE awaiting_merge_branch IS NOT NULL
         UNION SELECT branch FROM audit_runs WHERE branch IS NOT NULL",
    )?;
    // A run names its branches, and its shadows', by the start of its own id.
    let live_runs = column(
        conn,
        "SELECT substr(id, 1, 8) FROM workflow_runs
          WHERE status NOT IN ('Success', 'Failed', 'Cancelled', 'StoppedByGuard', 'Partial')",
    )?;
    Ok(named.iter().any(|one| one == branch)
        || live_runs.iter().any(|run| branch.contains(run.as_str())))
}

/// Time since anything was done in a checkout: its folder, and the files git
/// writes for it at each command. `None` when one of them cannot be read.
fn unused_for(path: &Path, admin: &Path) -> Option<Duration> {
    let mut idle = disk_usage::idle_seconds(path)?;
    for name in ["index", "HEAD", "logs/HEAD"] {
        idle = idle.min(disk_usage::idle_seconds(&admin.join(name))?);
    }
    Some(Duration::from_secs(idle))
}

/// Time since a branch was made or moved, from its own log: the date of its
/// commit says nothing of it.
fn branch_unused_for(common: &Path, branch: &str) -> Option<Duration> {
    let log = common.join("logs/refs/heads").join(branch);
    disk_usage::idle_seconds(&log).map(Duration::from_secs)
}

/// The checkouts Kronn made in `repo` that were not used for `grace`.
fn unused_checkouts(repo: &Path, grace: Duration) -> Vec<PathBuf> {
    let base = worktree::worktree_base_dir(repo);
    let base = std::fs::canonicalize(&base).unwrap_or(base);
    lane_git::registered_worktrees(repo)
        .unwrap_or_default()
        .into_iter()
        .filter(|row| row.admin.is_some() && row.readable && !row.prunable)
        .filter(|row| {
            row.branch.as_deref().is_some_and(is_generated)
                && row.path.parent().is_some_and(|parent| {
                    std::fs::canonicalize(parent).is_ok_and(|parent| parent == base)
                })
                && row
                    .admin
                    .as_deref()
                    .and_then(|admin| unused_for(&row.path, admin))
                    .is_some_and(|idle| idle >= grace)
        })
        .map(|row| row.path)
        .collect()
}

async fn recorded(
    db: &Database,
    value: String,
    ask: fn(&Connection, &str) -> rusqlite::Result<bool>,
) -> bool {
    // An unreadable record is never the absence of one.
    db.with_conn(move |conn| Ok(ask(conn, &value)?))
        .await
        .unwrap_or(true)
}

/// Removes a checkout that holds nothing, its branch left to the second pass:
/// no change, no commit its base lacks, no ignored file nothing regenerates,
/// no checkout inside it.
async fn remove_empty(db: &Database, repo: &Path, path: &Path) -> anyhow::Result<bool> {
    let found = workspace::inspect_run_checkout(repo, path)
        .await
        .map_err(anyhow::Error::msg)?;
    let InterruptedCheckout::Removable {
        branch,
        preserve: None,
        ..
    } = found
    else {
        return Ok(false);
    };
    let Some(name) = path.file_name() else {
        return Ok(false);
    };
    let (root, looked) = (repo.to_path_buf(), path.to_path_buf());
    let empty = tokio::task::spawn_blocking(move || {
        Ok::<_, String>(
            worktree::nested_worktrees(&root, &looked)?.is_empty()
                && worktree::unsaved_work(&root, &looked, "it")?.is_none(),
        )
    })
    .await?
    .map_err(anyhow::Error::msg)?;
    // The records last: one written meanwhile is seen.
    if !empty
        || !is_generated(&branch)
        || recorded(db, name.to_string_lossy().into_owned(), folder_is_recorded).await
        || recorded(db, branch, branch_is_recorded).await
    {
        return Ok(false);
    }
    let (root, taken) = (repo.to_path_buf(), path.to_path_buf());
    tokio::task::spawn_blocking(move || worktree::remove_ownerless_worktree(&root, &taken))
        .await?
        .map_err(anyhow::Error::msg)?;
    Ok(true)
}

/// What one pass took from a repository.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Reconciled {
    pub checkouts: Vec<PathBuf>,
    pub branches: Vec<String>,
}

/// One pass over `repo`: the empty checkouts no record names, then the merged
/// `kronn/…` branches no checkout and no live record uses. Backups stay.
pub(crate) async fn reconcile(db: &Database, repo: &Path, grace: Duration) -> Reconciled {
    // Spelled as the registrations are: a removal compares the two.
    let repo = &lane_git::without_verbatim_prefix(crate::core::fs_guard::real_path(repo));
    let mut done = Reconciled::default();
    let root = repo.to_path_buf();
    let unused = tokio::task::spawn_blocking(move || unused_checkouts(&root, grace))
        .await
        .unwrap_or_default();
    for path in unused {
        match remove_empty(db, repo, &path).await {
            Ok(true) => done.checkouts.push(path),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(path = %path.display(), "ownerless worktree kept: {error:#}")
            }
        }
    }
    let root = repo.to_path_buf();
    let unused = tokio::task::spawn_blocking(move || {
        let common = lane_git::common_dir_of(&root).ok()?;
        let defaults = lane_git::default_branch_refs(&root);
        let mut refs = kronn_refs(&root)?;
        refs.retain(|one| {
            one.merged
                && !one.backup
                && is_generated(&one.name)
                && !defaults.contains(&format!("refs/heads/{}", one.name))
                && branch_unused_for(&common, &one.name).is_some_and(|idle| idle >= grace)
        });
        Some(refs)
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_default();
    for found in unused {
        if recorded(db, found.name.clone(), branch_is_recorded).await {
            continue;
        }
        // At the commit judged merged only, and never under a checkout.
        match workspace::delete_branch_at(repo, &found.name, &found.sha).await {
            Ok(()) => done.branches.push(found.name),
            Err(error) => tracing::debug!(branch = %found.name, "merged branch kept: {error:#}"),
        }
    }
    done
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "disk_reconcile_test.rs"]
mod tests;
