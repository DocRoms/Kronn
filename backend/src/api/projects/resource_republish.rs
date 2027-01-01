//! What a project published is published again when it is saved in Kronn (KT-2202), for the
//! projects whose person asked for it. Only a resource the repository already holds, left
//! there as it was last aligned: a first publication, a conflict and an approval stay a
//! person's, in the repository panel. It writes files and never commits. Skills are not
//! followed: they are not rows of the database, so their edits raise no signal.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use tokio_util::sync::CancellationToken;

use super::resources::{publish_one, PublishedProject};
use crate::db::Database;
use crate::models::{ProjectRepositoryResourceKind, PublishProjectRepositoryResourceRequest};

type Refused = BTreeMap<(String, &'static str, String), String>;

/// Why a resource was not published on save, by project, kind and id: the repository panel
/// shows it. Kept in memory, since each start tries again.
static REFUSED: Mutex<Refused> = Mutex::new(BTreeMap::new());

pub(super) fn refusal(
    project: &str,
    kind: ProjectRepositoryResourceKind,
    id: &str,
) -> Option<String> {
    let refused = REFUSED.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (project.to_string(), kind.identity_kind(), id.to_string());
    refused.get(&key).cloned()
}

/// Whether something still waits for a Git operation to end: nothing will signal that.
pub(super) async fn republish_saved(db: &Arc<Database>, shutdown: &CancellationToken) -> bool {
    let projects = match db
        .with_read_conn(crate::db::repository_resources::published_on_save)
        .await
    {
        Ok(projects) => projects,
        Err(error) => {
            tracing::warn!("Publishing on save: cannot list the projects: {error}");
            return false;
        }
    };
    let mut waiting = false;
    for project_id in projects {
        if shutdown.is_cancelled() {
            break;
        }
        match republish_project(db, &project_id, shutdown).await {
            Ok(held_back) => waiting |= held_back,
            Err(error) => {
                tracing::warn!("Publishing on save in project {project_id} failed: {error}")
            }
        }
    }
    waiting
}

async fn republish_project(
    db: &Arc<Database>,
    project_id: &str,
    shutdown: &CancellationToken,
) -> anyhow::Result<bool> {
    let id = project_id.to_string();
    let root = db
        .with_read_conn(move |conn| {
            crate::db::projects::get_project(conn, &id)?
                .map(|project| crate::core::scanner::resolve_host_path(&project.path))
                .ok_or_else(|| anyhow::anyhow!("Project not found"))
        })
        .await?;
    // Before its files are read: a merge may leave conflict marks in any of them.
    if tokio::task::spawn_blocking(move || git_is_busy(&root)).await? {
        tracing::debug!("Publishing on save waits for the Git operation of project {project_id}");
        return Ok(true);
    }
    let id = project_id.to_string();
    let changed = db
        .with_dedicated_read_conn(move |conn| Ok(PublishedProject::read(conn, &id)?.changed(conn)))
        .await?;
    for (kind, id) in changed {
        if shutdown.is_cancelled() {
            break;
        }
        let (project, resource) = (project_id.to_string(), id.clone());
        let published = db
            .with_conn(move |conn| {
                // Checked again where nothing else writes: a person may have acted meanwhile.
                let now = PublishedProject::read(conn, &project)?;
                let Some(entry) = now.to_publish(conn, kind, &resource)? else {
                    return Ok(());
                };
                let request = PublishProjectRepositoryResourceRequest {
                    kind,
                    id: resource,
                    carry_values: None,
                    overwrite_repository_changes: false,
                };
                publish_one(conn, &project, request, Some(&entry)).map(|_| ())
            })
            .await;
        let key = (project_id.to_string(), kind.identity_kind(), id.clone());
        let mut refused = REFUSED.lock().unwrap_or_else(PoisonError::into_inner);
        match published {
            Ok(()) => refused.remove(&key),
            Err(error) => {
                tracing::warn!("Publishing {kind:?} {id} on save: {error}");
                refused.insert(key, error.to_string())
            }
        };
    }
    Ok(false)
}

/// A merge or a rebase in progress owns the working copy: nothing is added under it.
fn git_is_busy(root: &Path) -> bool {
    // lane-git-allow: reads where this project's Git folder is.
    let answer = crate::core::cmd::project_git_cmd()
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--absolute-git-dir"])
        .output();
    let Ok(answer) = answer.map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
    else {
        return false;
    };
    let folder = answer.trim();
    !folder.is_empty()
        && [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
        ]
        .iter()
        .any(|name| PathBuf::from(folder).join(name).exists())
}
