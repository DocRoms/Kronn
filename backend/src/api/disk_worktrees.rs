//! KT-1197. Read-only, operator-only Git inventory. Registrations never become
//! purge candidates. In particular no filesystem lookup follows an external path.

use crate::agents::runner::{self, ClaudeSandboxCatalogueReceipt, ClaudeSandboxCatalogueRoot};
use crate::core::{lane_git, worktree};
use crate::models::{ApiErrorCode, ApiResponse};
use crate::AppState;
use axum::{
    extract::{Query, State},
    Json,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Deserialize)]
pub struct ProjectQuery {
    project_id: String,
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorktreeOrigin {
    Discussion {
        id: String,
        title: String,
        managed: bool,
    },
    Execution {
        id: String,
        title: String,
        managed: bool,
    },
    Run {
        id: String,
        title: String,
    },
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DiskWorktree {
    path: String,
    branch: Option<String>,
    main: bool,
    external: bool,
    locked: bool,
    unavailable: bool,
    origin: Option<WorktreeOrigin>,
    /// Unix seconds of the last commit of its `kronn/…` branch, and whether the
    /// default branch holds it; `None` on another branch.
    #[ts(type = "number | null")]
    committed_at: Option<i64>,
    merged: Option<bool>,
    /// Whether deleting the folder would lose files; `None` when nobody looked:
    /// only folders inside the checkout whose branch has a name Kronn writes are read.
    unsaved: Option<bool>,
}

/// KT-1197 — a `kronn/…` branch no checkout is on, or a backup Kronn wrote.
#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DiskGitRef {
    name: String,
    backup: bool,
    #[ts(type = "number")]
    committed_at: i64,
    merged: bool,
    /// The task whose workspace had this branch.
    task: Option<String>,
}

#[derive(Debug, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DiskWorktrees {
    entries: Vec<DiskWorktree>,
    refs: Vec<DiskGitRef>,
    partial: bool,
    count: usize,
    path_bytes: usize,
    max_count: usize,
    max_path_bytes: usize,
    applies: bool,
    over_limit: bool,
}

fn inventory(roots: Vec<ClaudeSandboxCatalogueRoot>) -> DiskWorktrees {
    let mut repos = HashSet::new();
    let mut paths = HashSet::new();
    let mut entries = Vec::new();
    let mut refs = Vec::new();
    let mut partial = false;
    for root in roots {
        let Ok(common) = lane_git::common_dir_of(&root.path) else {
            partial = true;
            continue;
        };
        if !repos.insert(common) {
            continue;
        }
        let Ok(rows) = lane_git::registered_worktrees(&root.path) else {
            partial = true;
            continue;
        };
        // Git counts a bare root but there is no corresponding checkout to show.
        partial |= rows.first().is_none_or(|row| row.admin.is_some());
        let mut found = super::reconcile::kronn_refs(&root.path).unwrap_or_else(|| {
            partial = true;
            Vec::new()
        });
        for row in rows {
            let path = row.path.to_string_lossy().into_owned();
            partial |= !row.readable || path.chars().any(char::is_control);
            if !paths.insert(path.clone()) {
                continue;
            }
            let at = found
                .iter()
                .position(|one| !one.backup && Some(&one.name) == row.branch.as_ref());
            let on = at.map(|at| found.swap_remove(at));
            let readable = row.readable && !row.prunable;
            let generated = row
                .branch
                .as_deref()
                .is_some_and(super::reconcile::is_generated);
            let looked = generated && readable && row.inside_checkout && row.admin.is_some();
            entries.push(DiskWorktree {
                committed_at: on.as_ref().map(|on| on.committed_at),
                merged: on.map(|on| on.merged),
                unsaved: looked
                    .then(|| worktree::unsaved_work(&root.path, &row.path, "it").ok())
                    .flatten()
                    .map(|work| work.is_some()),
                path,
                branch: row.branch,
                main: row.admin.is_none(),
                external: !row.inside_checkout,
                locked: row.locked,
                unavailable: !readable,
                origin: None,
            });
        }
        refs.extend(found.into_iter().map(|one| DiskGitRef {
            name: one.name,
            backup: one.backup,
            committed_at: one.committed_at,
            merged: one.merged,
            task: None,
        }));
    }
    // Oldest first: what is worth a look.
    refs.sort_by(|a, b| (a.committed_at, &a.name).cmp(&(b.committed_at, &b.name)));
    // Same distinct paths and byte accounting as the Claude launch check,
    // using the guarded registration reader instead of spawning git in lanes.
    let receipt = ClaudeSandboxCatalogueReceipt {
        common_dir_count: repos.len(),
        worktree_count: paths.len(),
        worktree_bytes: paths.iter().map(String::len).sum(),
    };
    DiskWorktrees {
        entries,
        refs,
        partial,
        count: receipt.worktree_count,
        path_bytes: receipt.worktree_bytes,
        max_count: runner::MAX_CLAUDE_SANDBOX_WORKTREES,
        max_path_bytes: runner::MAX_CLAUDE_SANDBOX_WORKTREE_BYTES,
        applies: crate::agents::host_is_macos(),
        over_limit: !receipt.within_caps(),
    }
}

// One query for the entire catalogue. Match a recorded path exactly, never a
// branch or directory name. Prefer attached workspaces over legacy records.
// Where paths have been reused, keep the latest record at the same priority.
fn origins(conn: &rusqlite::Connection, entries: &mut [DiskWorktree]) -> rusqlite::Result<()> {
    let mut pending: HashMap<_, _> = entries
        .iter_mut()
        .filter(|e| !e.main && !e.unavailable)
        .map(|e| (e.path.as_str(), &mut e.origin))
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let paths = serde_json::Value::from(pending.keys().copied().collect::<Vec<_>>()).to_string();
    let mut statement = conn.prepare(
        "WITH candidates(path, priority, stamp, kind, id, title, managed) AS (
           SELECT coalesce(dw.canonical_path, dw.workspace_path), 1, dw.updated_at,
                  CASE WHEN te.id IS NULL THEN 'discussion' ELSE 'execution' END,
                  coalesce(te.id, d.id),
                  coalesce('KT-' || pt.task_number, d.title), dw.ownership = 'managed'
             FROM discussion_workspaces dw
             JOIN discussions d ON d.id = dw.disc_id
             LEFT JOIN task_executions te ON te.id = dw.task_execution_id
             LEFT JOIN planning_tasks pt ON pt.id = te.task_id
            WHERE dw.state = 'attached'
           UNION ALL
           SELECT d.workspace_path, 2, d.updated_at, 'discussion', d.id, d.title, 1
             FROM discussions d WHERE d.workspace_path IS NOT NULL
              AND NOT EXISTS (SELECT 1 FROM discussion_workspaces dw WHERE dw.disc_id = d.id
                  AND (dw.workspace_path = d.workspace_path OR dw.canonical_path = d.workspace_path))
           UNION ALL
           SELECT r.workspace_path, 2, r.started_at, 'run', r.id, w.name, 1
             FROM workflow_runs r JOIN workflows w ON w.id = r.workflow_id
            WHERE r.workspace_path IS NOT NULL
         ) SELECT path, kind, id, title, managed FROM candidates
            WHERE path IN (SELECT value FROM json_each(?1))
            ORDER BY priority, stamp DESC, id")?;
    let mut rows = statement.query([paths])?;
    while let Some(row) = rows.next()? {
        let Some(slot) = pending.remove(row.get::<_, String>(0)?.as_str()) else {
            continue;
        };
        let id = row.get(2)?;
        let title = row.get(3)?;
        let managed = row.get(4)?;
        *slot = Some(match row.get::<_, String>(1)?.as_str() {
            "execution" => WorktreeOrigin::Execution { id, title, managed },
            "run" => WorktreeOrigin::Run { id, title },
            _ => WorktreeOrigin::Discussion { id, title, managed },
        });
    }
    Ok(())
}

/// The task each branch was made for, from the workspace that recorded it.
fn ref_tasks(conn: &rusqlite::Connection, refs: &mut [DiskGitRef]) -> rusqlite::Result<()> {
    let mut statement = conn.prepare(
        "SELECT dw.branch, pt.task_number FROM discussion_workspaces dw
           JOIN task_executions te ON te.id = dw.task_execution_id
           JOIN planning_tasks pt ON pt.id = te.task_id",
    )?;
    let tasks = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<HashMap<_, _>>>()?;
    for one in refs.iter_mut().filter(|one| !one.backup) {
        one.task = tasks.get(&one.name).map(|number| format!("KT-{number}"));
    }
    Ok(())
}

/// GET /api/maintenance/disk/worktrees?project_id=... . Deliberately absent
/// from the bridge allowlist, including for a caller in the same project.
pub async fn list(
    State(state): State<AppState>,
    Query(query): Query<ProjectQuery>,
) -> Json<ApiResponse<DiskWorktrees>> {
    let failed = || {
        Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            "Could not read the Git inventory",
        ))
    };
    let project = match state
        .db
        .with_read_conn(move |conn| crate::db::projects::get_project(conn, &query.project_id))
        .await
    {
        Ok(Some(project)) => project,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                "Project not found",
            ))
        }
        Err(_) => return failed(),
    };
    let Ok(mut view) = tokio::task::spawn_blocking(move || {
        inventory(runner::claude_sandbox_catalogue_roots(&project))
    })
    .await
    else {
        return failed();
    };
    match state
        .db
        .with_read_conn(move |conn| {
            origins(conn, &mut view.entries)?;
            ref_tasks(conn, &mut view.refs)?;
            Ok(view)
        })
        .await
    {
        Ok(view) => Json(ApiResponse::ok(view)),
        Err(_) => failed(),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    #[test]
    fn disk_worktrees_honours_both_claude_limits() {
        let tmp = tempfile::tempdir().unwrap();
        let root = || ClaudeSandboxCatalogueRoot {
            label: "fixture".into(),
            path: tmp.path().into(),
        };
        assert!(crate::core::cmd::git_cmd()
            .current_dir(tmp.path())
            .args(["init", "-b", "main"])
            .status()
            .unwrap()
            .success());
        let registration = |i: usize, len: usize| {
            let admin = tmp.path().join(".git/worktrees").join(i.to_string());
            std::fs::create_dir_all(&admin).unwrap();
            let text = format!("/fixture/{i}/{}/.git", "a".repeat(len));
            std::fs::write(admin.join("gitdir"), text).unwrap();
            std::fs::write(admin.join("HEAD"), "ref: refs/heads/test\n").unwrap();
        };
        let limit = runner::MAX_CLAUDE_SANDBOX_WORKTREES;
        for i in 1..limit {
            registration(i, 1);
        }
        let full = inventory(vec![root()]);
        assert_eq!(full.count, limit);
        assert!(!full.over_limit);
        for i in 1..limit {
            registration(i, 600);
        }
        let long = inventory(vec![root()]);
        assert_eq!(long.count, limit);
        assert!(long.path_bytes > long.max_path_bytes && long.over_limit);
        for i in 1..=limit {
            registration(i, 1);
        }
        let over = inventory(vec![root()]);
        assert_eq!(over.count, limit + 1);
        assert!(over.path_bytes < over.max_path_bytes && over.over_limit);
    }

    #[test]
    fn disk_worktrees_says_which_kronn_folder_holds_unsaved_work() {
        let tmp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(tmp.path()).unwrap();
        let repo = crate::core::lane_git::without_verbatim_prefix(root).join("repo");
        std::fs::create_dir(&repo).unwrap();
        let git = |args: &[&str]| {
            let done = crate::core::cmd::git_cmd()
                .current_dir(&repo)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .status()
                .unwrap();
            assert!(done.success(), "{args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["commit", "-q", "--allow-empty", "-m", "one"]);
        let folder = |name: &str, branch: &str| {
            let path = repo.join(".kronn/worktrees").join(name);
            git(&[
                "worktree",
                "add",
                "-q",
                "-b",
                branch,
                path.to_str().unwrap(),
            ]);
            path
        };
        folder("clean", "kronn/task/kt-1-0a1b2c3d");
        std::fs::write(
            folder("dirty", "kronn/task/kt-2-4e5f6a7b").join("new.txt"),
            "x",
        )
        .unwrap();
        for (name, branch) in [("own", "my-branch"), ("notes", "kronn/notes")] {
            std::fs::write(folder(name, branch).join("new.txt"), "x").unwrap();
        }
        let view = inventory(vec![ClaudeSandboxCatalogueRoot {
            label: "fixture".into(),
            path: repo.clone(),
        }]);
        let unsaved = |end: &str| {
            let entry = view.entries.iter().find(|e| e.path.ends_with(end));
            entry.unwrap().unsaved
        };
        assert_eq!(unsaved("clean"), Some(false));
        assert_eq!(unsaved("dirty"), Some(true));
        for name in ["own", "notes"] {
            assert_eq!(
                unsaved(name),
                None,
                "{name}: a folder of the user is not read"
            );
        }
        assert_eq!(unsaved("repo"), None);
    }

    #[test]
    fn disk_worktrees_keeps_unreadable_roots_visible_as_a_gap() {
        let tmp = tempfile::tempdir().unwrap();
        let root = || ClaudeSandboxCatalogueRoot {
            label: "fixture".into(),
            path: tmp.path().into(),
        };
        let view = inventory(vec![root()]);
        assert!(view.partial);
        assert!(view.entries.is_empty());
        assert!(crate::core::cmd::git_cmd()
            .current_dir(tmp.path())
            .args(["init", "-b", "main"])
            .status()
            .unwrap()
            .success());
        let view = inventory(vec![root(), root()]);
        assert!(!view.partial);
        assert_eq!(view.count, 1);
        assert_eq!(view.entries.len(), 1);
        assert!(!view.over_limit);
    }
}
