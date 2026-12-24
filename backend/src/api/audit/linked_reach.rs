//! KT-2457 — which repositories linked to an audited project its agent reads.
//!
//! Decided at each step, from the links and the grants as they are then. The
//! same decision opens the checkouts and writes what the prompt says of them. A
//! repository Kronn cannot open is named with the reason; the audit goes on.

use std::path::{Path, PathBuf};

use crate::agents::read_only_repos::{linked_refusal, VerifiedCheckout};
use crate::agents::runner::RegisteredProjects;
use crate::db::trust::TrustOrigin;
use crate::models::{AgentType, LinkedRepo};

pub(super) struct Launch<'a> {
    /// `None` when the launcher was not bound to a project: nothing is linked.
    pub project_id: Option<&'a str>,
    pub agent: &'a AgentType,
    pub work_dir: &'a Path,
    /// The launch that opened the audit; `None` for a human.
    pub opener: Option<&'a TrustOrigin>,
    /// The agent runs outside Kronn's confinement (Accès complet).
    pub unconfined: bool,
}

#[derive(Debug, Default)]
pub(super) struct LinkedReach {
    /// Opened to read, never to write. Empty for an unconfined agent.
    pub open: Vec<VerifiedCheckout>,
    pub prompt: Option<String>,
}

/// A link of the project. `checked` is the directory whose readers were checked: only
/// that one opens, whatever the location leads to by then.
struct Link {
    repo: LinkedRepo,
    checked: Option<PathBuf>,
}

/// What one step reads of Kronn's projects, all of the same moment: a project
/// registered between two reads would be missing from the closed ones.
fn read_step(
    conn: &rusqlite::Connection,
    project_id: Option<&str>,
    opener: Option<&TrustOrigin>,
) -> anyhow::Result<(RegisteredProjects, Vec<Link>)> {
    let snapshot = conn.unchecked_transaction()?;
    let repos = match project_id {
        Some(project_id) => linked_for(&snapshot, project_id, opener)?,
        None => Vec::new(),
    };
    Ok((RegisteredProjects::from_conn(&snapshot), repos))
}

/// The step's registered projects, for its launch, and what it reads of the linked
/// repositories.
pub(super) async fn plan(
    db: &crate::db::Database,
    launch: Launch<'_>,
) -> (RegisteredProjects, LinkedReach) {
    let project_id = launch.project_id.map(str::to_owned);
    let opener = launch.opener.cloned();
    let (registered, repos) = match db
        .with_read_conn(move |conn| read_step(conn, project_id.as_deref(), opener.as_ref()))
        .await
    {
        Ok(read) => read,
        Err(error) => {
            tracing::warn!("Linked repositories not read, none is opened: {error}");
            (RegisteredProjects::read(db).await, Vec::new())
        }
    };
    let reach = open(&registered, repos, &launch).await;
    (registered, reach)
}

async fn open(
    registered: &RegisteredProjects,
    links: Vec<Link>,
    launch: &Launch<'_>,
) -> LinkedReach {
    if links.is_empty() {
        return LinkedReach::default();
    }
    let agent = launch.agent.clone();
    let work_dir = launch.work_dir.to_path_buf();
    let registered = match registered {
        RegisteredProjects::Known(paths) => Ok(paths.clone()),
        RegisteredProjects::Unknown(_) => Err(()),
    };
    let unconfined = launch.unconfined;
    tokio::task::spawn_blocking(move || decide(&links, &agent, &work_dir, registered, unconfined))
        .await
        .unwrap_or_default()
}

/// The project's links; of an audit an agent opened, only those every room behind
/// it reads, all the projects registered at its path included. An origin with no
/// room reads none.
fn linked_for(
    conn: &rusqlite::Connection,
    project_id: &str,
    opener: Option<&TrustOrigin>,
) -> anyhow::Result<Vec<Link>> {
    let Some(project) = crate::db::projects::get_project(conn, project_id)? else {
        return Ok(Vec::new());
    };
    let Some(opener) = opener else {
        let link = |repo| Link {
            repo,
            checked: None,
        };
        return Ok(project.linked_repos.into_iter().map(link).collect());
    };
    if opener.discussion_ids.is_empty() {
        return Ok(Vec::new());
    }
    let real = |location: &str| {
        crate::core::task_worker_sandbox::real_path(&crate::core::host_paths::resolve_host_path(
            location,
        ))
    };
    let mut registered: Vec<(PathBuf, String)> = Vec::new();
    for project in crate::db::projects::list_projects(conn)? {
        if !project.path.trim().is_empty() {
            registered.push((real(&project.path), project.id));
        }
    }
    let mut kept = Vec::new();
    for repo in project.linked_repos {
        let Some(location) = repo.local_location() else {
            continue;
        };
        let path = real(location);
        let mut ids = registered
            .iter()
            .filter(|(known, _)| *known == path)
            .map(|(_, id)| id)
            .peekable();
        let mut read_by_all = ids.peek().is_some();
        for id in ids {
            for room in &opener.discussion_ids {
                read_by_all &= crate::db::discussion_scope::room_reads_project(conn, room, id)?;
            }
        }
        if read_by_all {
            kept.push(Link {
                repo,
                checked: Some(path),
            });
        }
    }
    Ok(kept)
}

fn decide(
    links: &[Link],
    agent: &AgentType,
    work_dir: &Path,
    registered: Result<Vec<PathBuf>, ()>,
    unconfined: bool,
) -> LinkedReach {
    let mut open: Vec<VerifiedCheckout> = Vec::new();
    let mut said = Vec::new();
    for Link { repo, checked } in links {
        let checkout = match (repo.local_location(), &registered) {
            (None, _) => Err("it is a remote address".to_string()),
            (Some(location), _) if unconfined => {
                let path = crate::core::host_paths::resolve_host_path(location);
                said.push(if path.is_dir() {
                    "Readable by absolute path.".to_string()
                } else {
                    "Not readable: this path is not a directory on this machine.".into()
                });
                continue;
            }
            (Some(_), Err(())) => {
                Err("Kronn could not read its list of projects for this step".into())
            }
            (Some(location), Ok(registered)) => VerifiedCheckout::verify(agent, work_dir, location)
                .and_then(|checkout| {
                    if checked.as_deref().is_some_and(|at| at != checkout.root()) {
                        return Err("its path changed during the check".into());
                    }
                    match linked_refusal(agent, work_dir, registered, &checkout) {
                        Some(why) => Err(why),
                        None => Ok(checkout),
                    }
                }),
        };
        said.push(match checkout {
            Ok(checkout) => {
                let line = format!(
                    "Readable: use your file-reading tools on `{}`. Its secrets stay closed.",
                    checkout.root().display()
                );
                if !open.contains(&checkout) {
                    open.push(checkout);
                }
                line
            }
            Err(why) => {
                tracing::warn!(repo = %repo.name, "Linked repository not opened for this audit: {why}");
                format!("Not readable: {}.", why.trim_end_matches('.'))
            }
        });
    }
    let repos: Vec<LinkedRepo> = links.iter().map(|link| link.repo.clone()).collect();
    let said_of = |repo: &LinkedRepo| {
        let at = repos.iter().position(|each| std::ptr::eq(each, repo));
        at.map(|at| said[at].clone()).unwrap_or_default()
    };
    // Nothing is read in a repository that stays closed, its docs included.
    let status_of = |repo: &LinkedRepo| {
        said_of(repo)
            .starts_with("Readable")
            .then(|| crate::core::linked_repo_docs::status_of(repo))
    };
    LinkedReach {
        prompt: crate::api::projects::format_linked_repos_for_prompt_with(
            &repos, &status_of, &said_of,
        ),
        open,
    }
}

#[cfg(all(test, feature = "full-tests"))]
#[path = "linked_reach_tests.rs"]
mod tests;
