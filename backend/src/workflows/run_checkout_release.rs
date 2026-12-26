//! KT-1197 — a run gives its checkouts back before its row is deleted.
//!
//! The row is the only record of where they are: deleted first, it left folders
//! no cleanup could find again.

use rusqlite::{params, Connection, OptionalExtension};
use std::path::{Path, PathBuf};

use crate::db::Database;
use crate::models::{KeptRun, RunStatus};
use crate::workflows::workspace::{self, InterruptedCheckout};

/// What [`release`] did for the runs it was asked about.
#[derive(Debug, Default)]
pub struct Released {
    /// Runs whose row can go: nothing of theirs is left on disk.
    pub deletable: Vec<String>,
    pub kept: Vec<KeptRun>,
    /// Branches left in place because they hold commits no base has.
    pub kept_branches: Vec<String>,
}

struct Candidate {
    run_id: String,
    status: RunStatus,
    workflow_name: String,
    project_path: Option<String>,
    workspace_path: Option<String>,
    shared: bool,
}

/// The runs of `workflow_id` (only `run_id` when given) with who else records
/// their checkout: a run outside the set, a discussion or a managed workspace.
fn candidates(
    conn: &Connection,
    workflow_id: &str,
    run_id: Option<&str>,
) -> anyhow::Result<Vec<Candidate>> {
    let mut ids = conn.prepare(
        "SELECT id FROM workflow_runs
          WHERE workflow_id = ?1 AND (?2 IS NULL OR id = ?2) ORDER BY started_at, id",
    )?;
    let ids = ids
        .query_map(params![workflow_id, run_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let workflow_name: String = conn
        .query_row(
            "SELECT name FROM workflows WHERE id = ?1",
            [workflow_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or_default();
    let mut found = Vec::new();
    for id in ids {
        let Some(run) = crate::db::workflows::get_run(conn, &id)? else {
            continue;
        };
        let project_path = conn
            .query_row(
                "SELECT project.path FROM workflow_runs run
                   JOIN workflows workflow ON workflow.id = run.workflow_id
                   JOIN projects project
                     ON project.id = COALESCE(run.project_id, workflow.project_id)
                  WHERE run.id = ?1",
                [&id],
                |row| row.get(0),
            )
            .optional()?;
        let shared = match &run.workspace_path {
            Some(path) => conn.query_row(
                "SELECT EXISTS (SELECT 1 FROM workflow_runs other
                                 WHERE other.workspace_path = ?1 AND other.id <> ?2
                                   -- Deleted with this one, unless it is unfinished: that one stays.
                                   AND (?3 IS NOT NULL OR other.workflow_id <> ?4
                                        OR other.status IN ('Pending', 'Running',
                                                            'WaitingApproval', 'WaitingQuota')))
",
                params![path, id, run_id, workflow_id],
                |row| row.get::<_, bool>(0),
            )? || match Path::new(path).file_name() {
                Some(name) => crate::db::discussion_workspaces::folder_is_occupied(conn, &name.to_string_lossy())?,
                None => true,
            },
            None => false,
        };
        found.push(Candidate {
            run_id: id,
            status: run.status,
            workflow_name: workflow_name.clone(),
            project_path,
            workspace_path: run.workspace_path,
            shared,
        });
    }
    Ok(found)
}

/// The repository a managed checkout belongs to: the project's, else the folder
/// above `.kronn/worktrees` when the run's project is gone.
fn repository_of(project_path: Option<&str>, checkout: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = project_path {
        return Some(crate::core::scanner::resolve_host_path(path));
    }
    checkout?
        .ancestors()
        .find(|folder| folder.ends_with(".kronn/worktrees"))?
        .parent()?
        .parent()
        .map(Path::to_path_buf)
}

/// Gives back the checkouts of `workflow_id`'s runs, or of `run_id` alone. One
/// that is in progress, or whose folder holds work, is kept with the reason.
pub async fn release(
    db: &Database,
    workflow_id: &str,
    run_id: Option<&str>,
) -> anyhow::Result<Released> {
    let (workflow, run) = (workflow_id.to_string(), run_id.map(str::to_string));
    let found = db
        .with_conn(move |conn| candidates(conn, &workflow, run.as_deref()))
        .await?;
    let mut released = Released::default();
    for candidate in found {
        match release_one(&candidate).await {
            Ok(branch) => {
                released.kept_branches.extend(branch);
                released.deletable.push(candidate.run_id);
            }
            Err(reason) => released.kept.push(KeptRun {
                run_id: candidate.run_id,
                reason,
            }),
        }
    }
    released.kept_branches.sort();
    released.kept_branches.dedup();
    Ok(released)
}

/// `Ok(Some(branch))`: gone, and `branch` stays for its commits. `Err`: kept.
async fn release_one(candidate: &Candidate) -> Result<Option<String>, String> {
    // Before anything is removed, its test checkout included.
    match candidate.status {
        RunStatus::Pending | RunStatus::Running => {
            return Err("the run is in progress: stop it first".into())
        }
        RunStatus::WaitingApproval | RunStatus::WaitingQuota => {
            return Err("the run is paused: cancel it first".into())
        }
        _ => {}
    }
    let checkout = candidate
        .workspace_path
        .as_deref()
        .map(crate::core::scanner::resolve_host_path);
    let Some(repo) = repository_of(candidate.project_path.as_deref(), checkout.as_deref()) else {
        return Ok(None);
    };
    release_test_checkout(&repo, &candidate.run_id).await?;

    let Some(path) = checkout.filter(|path| !candidate.shared && path.exists()) else {
        return Ok(None);
    };
    // Any other folder is not Kronn's to remove: the run worked in place.
    let managed = repo.join(".kronn").join("worktrees");
    if !path.starts_with(&managed) || path == managed {
        return Ok(None);
    }
    let shown = path.display();
    let kept = |what: String| format!("its folder {shown} holds {what}: save or discard it first");
    let on_branch = match workspace::inspect_run_checkout(&repo, &path).await {
        Ok(InterruptedCheckout::Removable {
            branch,
            head_sha,
            preserve,
        }) => Some((branch, head_sha, preserve)),
        // A pull request's commit, say: another ref holds it, nothing is lost.
        Ok(InterruptedCheckout::DetachedReachable) => None,
        Ok(InterruptedCheckout::Dirty { entries }) => {
            return Err(kept(format!("{entries} uncommitted change(s)")))
        }
        Ok(InterruptedCheckout::Detached) => return Err(kept("a commit on no branch".into())),
        Err(error) => return Err(format!("its folder {shown} cannot be read: {error}")),
    };
    // `.kronn/` is excluded from the status: a nested worktree has its own check.
    if let Some(found) = workspace::work_to_keep(&repo, &path).await {
        return Err(kept(found));
    }
    match workspace::remove_inspected_checkout(&repo, &path).await {
        Ok(None) => {}
        Ok(Some(reason)) => return Err(format!("its folder {shown} was not removed: {reason}")),
        Err(error) => return Err(format!("its folder {shown} was not removed: {error:#}")),
    }
    let Some((branch, head_sha, preserve)) = on_branch else {
        return Ok(None);
    };
    if preserve.is_some() {
        return Ok(Some(branch));
    }
    // Only the run's own branch, and only at the commit found integrated.
    if branch == workspace::build_branch_name(&candidate.workflow_name, &candidate.run_id) {
        if let Err(error) = workspace::delete_branch_at(&repo, &branch, &head_sha).await {
            tracing::warn!(run_id = %candidate.run_id, "{error}");
        }
    }
    Ok(None)
}

/// The operator's test checkout of the run, removed unless work was done in it.
async fn release_test_checkout(repo: &Path, run_id: &str) -> Result<(), String> {
    let path = repo.join(".kronn").join("test-runs").join(run_id);
    if !path.exists() {
        return Ok(());
    }
    let shown = path.display();
    // The status shows neither a submodule's own changes nor what is under `.kronn/`.
    for nested in [".gitmodules", ".kronn"] {
        let absent = std::fs::symlink_metadata(path.join(nested))
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
        if !absent {
            return Err(format!(
                "its test folder {shown} may hold another repository ({nested}): remove that folder first"
            ));
        }
    }
    match workspace::inspect_run_checkout(repo, &path).await {
        Ok(InterruptedCheckout::DetachedReachable) => {}
        Ok(_) => {
            return Err(format!(
                "its test folder {shown} holds changes: save them or remove that folder first"
            ))
        }
        Err(error) => return Err(format!("its test folder {shown} cannot be read: {error}")),
    }
    let (repo, id) = (repo.to_path_buf(), run_id.to_string());
    tokio::task::spawn_blocking(move || crate::core::worktree::remove_test_run_worktree(&repo, &id))
        .await
        .unwrap_or_else(|error| Err(format!("the removal stopped: {error}")))
        .map_err(|error| format!("its test folder {shown} was not removed: {error}"))
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "run_checkout_release_tests.rs"]
mod tests;
