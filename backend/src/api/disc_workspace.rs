//! KT-140 — joined-CLI workspace declaration and compact state.

use std::path::{Path, PathBuf};

use axum::{
    extract::{Path as AxumPath, Query, State},
    Json,
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::db::discussion_workspaces::{
    DiscussionWorkspace, HistoryLeaseAcquire, WorkspaceHistoryLease,
};
use crate::models::{ApiErrorCode, ApiResponse, Project};
use crate::AppState;

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscWorkspaceQuery {
    pub source_agent: String,
    pub source_session_id: String,
    /// A folder to place: is it in the discussion's project?
    #[serde(default)]
    pub folder: Option<String>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscWorkspaceSetRequest {
    pub source_agent: String,
    pub source_session_id: String,
    pub workspace_path: String,
    #[serde(default)]
    pub task_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct DiscWorkspaceState {
    pub disc_id: String,
    pub session_pk: i64,
    pub current: Option<DiscussionWorkspace>,
    /// Whether the `folder` asked about is in this discussion's project. Absent when it
    /// was not asked, or when the folder is in no repository Kronn can read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub folder_in_project: Option<bool>,
    pub workspaces: Vec<DiscussionWorkspace>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct DiscWorkspaceBlocker {
    pub kind: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct DiscWorkspaceSetResponse {
    pub workspace: DiscussionWorkspace,
    pub blockers: Vec<DiscWorkspaceBlocker>,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct DiscWorkspaceHistoryLeaseRequest {
    pub source_agent: String,
    pub source_session_id: String,
    /// `acquire` (or idempotent renewal) / `release`.
    pub action: String,
    #[serde(default)]
    pub backup_ref: Option<String>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[ts(export)]
pub struct DiscWorkspaceHistoryLeaseResponse {
    pub acquired: bool,
    pub advisory: bool,
    pub lease: Option<WorkspaceHistoryLease>,
    pub blocker: Option<DiscWorkspaceBlocker>,
}

#[derive(Debug)]
struct ValidatedWorkspace {
    project_id: String,
    workspace_path: String,
    canonical_path: String,
    branch: String,
    head_sha: String,
    blockers: Vec<DiscWorkspaceBlocker>,
}

fn required_identity(
    source_agent: &str,
    source_session_id: &str,
) -> Result<(String, String), &'static str> {
    let (source_agent, source_session_id) =
        crate::db::discussion_sessions::named_session(source_agent, source_session_id)
            .ok_or("source_agent and source_session_id are required")?;
    if source_agent.chars().count() > 80 || source_session_id.chars().count() > 512 {
        return Err("source_agent or source_session_id exceeds the supported length");
    }
    Ok((source_agent, source_session_id))
}

fn git_value(cwd: &Path, args: &[&str]) -> Result<String, String> {
    // `cwd` may be a Kronn-managed worktree a worker writes: pinned there, and bounded in time.
    let mut command = crate::core::lane_git::git_keeping_owner_hooks(cwd)?;
    command.args(args);
    let output = crate::core::lane_git::snapshot::bounded_output(
        command,
        args.first().copied().unwrap_or_default(),
    )?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(if stderr.is_empty() {
            format!("git {} failed", args.join(" "))
        } else {
            stderr
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// The commit `backup_ref` names, read as a revision only (KT-2100), and only when that very
/// ref exists: git would also take a branch the agent named `refs/kronn-backup/…`.
fn backup_ref_commit(cwd: &Path, backup_ref: &str) -> Result<String, String> {
    let full = git_value(
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--symbolic-full-name",
            "--end-of-options",
            backup_ref,
        ],
    )?;
    if full != backup_ref {
        return Err(format!("{backup_ref} is not a ref of its own"));
    }
    git_value(
        cwd,
        &[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{backup_ref}^{{commit}}"),
        ],
    )
}

fn git_common_dir(cwd: &Path) -> Result<PathBuf, String> {
    let value = git_value(cwd, &["rev-parse", "--git-common-dir"])?;
    let path = PathBuf::from(value);
    let resolved = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    resolved
        .canonicalize()
        .map_err(|error| format!("cannot canonicalize Git common dir: {error}"))
}

fn local_repo_roots(project: &Project) -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from(&project.path)];
    roots.extend(
        project
            .linked_repos
            .iter()
            .map(|repo| repo.location.trim())
            .filter(|location| {
                !location.is_empty()
                    && !location.starts_with("http://")
                    && !location.starts_with("https://")
                    && !location.starts_with("git@")
            })
            .map(PathBuf::from),
    );
    roots
}

/// Read from the registrations' files, no git run: one Kronn cannot read refuses (KT-2084).
/// A path outside the checkout is taken as its registration spells it, never resolved: git
/// writes it resolved, and Kronn does not look outside the checkout. One inside it is resolved
/// there only: a link that leads out of the checkout is not followed, and names no worktree.
fn registered_worktrees(repo_root: &Path) -> Result<Vec<PathBuf>, String> {
    Ok(crate::core::lane_git::registered_worktrees(repo_root)?
        .into_iter()
        .filter(|entry| entry.readable)
        .filter_map(|entry| {
            if entry.admin.is_none() {
                // The main worktree: where the repository itself is, not what a file says.
                entry.path.canonicalize().ok()
            } else if entry.inside_checkout {
                crate::core::lane_git::resolve_in_checkout(repo_root, &entry.path)
                    .and_then(|(real, present)| present.then_some(real))
            } else {
                crate::core::lane_git::plainly_spelled(&entry.path).then_some(entry.path)
            }
        })
        .collect())
}

fn validate_workspace(
    project_id: &str,
    repo_roots: Vec<PathBuf>,
    requested_path: &str,
) -> Result<ValidatedWorkspace, String> {
    let requested_path = requested_path.trim();
    if requested_path.is_empty() {
        return Err("workspace_path is required".into());
    }
    let requested = crate::core::scanner::resolve_host_path(requested_path);
    let requested = requested
        .canonicalize()
        .map_err(|error| format!("workspace path does not exist: {error}"))?;
    if !requested.is_dir() {
        return Err("workspace path is not a directory".into());
    }

    let top_level = PathBuf::from(git_value(&requested, &["rev-parse", "--show-toplevel"])?)
        .canonicalize()
        .map_err(|error| format!("cannot canonicalize Git worktree root: {error}"))?;
    let candidate_common = git_common_dir(&top_level)?;

    let mut matching_repo = None;
    for root in repo_roots {
        let root = crate::core::scanner::resolve_host_path(&root.to_string_lossy());
        let Ok(root) = root.canonicalize() else {
            continue;
        };
        let Ok(common) = git_common_dir(&root) else {
            continue;
        };
        if common == candidate_common {
            matching_repo = Some(root);
            break;
        }
    }
    let repo_root = matching_repo.ok_or_else(|| {
        "workspace does not belong to the discussion project repositories".to_string()
    })?;

    // Compare in Git's spelling. Keep the canonical path for the declaration.
    let git_root = crate::core::lane_git::without_verbatim_prefix(top_level.clone());
    let is_registered = registered_worktrees(&repo_root)?
        .into_iter()
        .any(|path| crate::core::lane_git::without_verbatim_prefix(path) == git_root);
    if !is_registered {
        return Err("workspace is not a registered Git worktree".into());
    }

    let branch = git_value(&top_level, &["branch", "--show-current"])?;
    if branch.is_empty() {
        return Err("detached HEAD worktrees cannot be declared".into());
    }
    let head_sha = git_value(&top_level, &["rev-parse", "HEAD"])?;
    // Within git's time bound (KT-2084); a managed worktree is judged from Kronn's copy of its
    // git state, as a removal judges it.
    let dirty_count = if crate::core::lane_git::managed_worktree_repo(&top_level).is_some() {
        let judged = crate::core::lane_git::snapshot::Snapshot::of_worktree(&top_level)?;
        crate::core::worktree::judged_dirty_files(&judged)?.len()
    } else {
        crate::api::git_ops::run_git_status(&top_level)?.files.len()
    };
    let blockers = if dirty_count == 0 {
        Vec::new()
    } else {
        vec![DiscWorkspaceBlocker {
            kind: "dirty".to_string(),
            message: format!("{dirty_count} uncommitted file(s) are present in this workspace"),
        }]
    };

    Ok(ValidatedWorkspace {
        project_id: project_id.to_string(),
        workspace_path: top_level.to_string_lossy().to_string(),
        canonical_path: top_level.to_string_lossy().to_string(),
        branch,
        head_sha,
        blockers,
    })
}

fn folder_in_project(roots: Vec<PathBuf>, folder: &str) -> Option<bool> {
    let resolve = |path: &str| {
        crate::core::scanner::resolve_host_path(path)
            .canonicalize()
            .ok()
    };
    let folder = resolve(folder)?;
    let roots: Vec<PathBuf> = roots
        .iter()
        .filter_map(|root| resolve(&root.to_string_lossy()))
        .collect();
    // A project need not be a repository.
    if roots.iter().any(|root| folder.starts_with(root)) {
        return Some(true);
    }
    let common = git_common_dir(&folder).ok()?;
    Some(
        roots
            .iter()
            .any(|root| git_common_dir(root).is_ok_and(|own| own == common)),
    )
}

async fn session_context(
    state: &AppState,
    source_agent: String,
    source_session_id: String,
) -> anyhow::Result<(crate::db::discussion_sessions::DiscussionSession, Project)> {
    state
        .db
        .with_read_conn(move |conn| {
            let session = crate::db::discussion_sessions::find_active_session(
                conn,
                &source_agent,
                &source_session_id,
            )?
            .ok_or_else(|| anyhow::anyhow!("joined CLI session not found"))?;
            let discussion = crate::db::discussions::get_discussion(conn, &session.disc_id)?
                .ok_or_else(|| anyhow::anyhow!("discussion not found"))?;
            let project_id = discussion
                .project_id
                .ok_or_else(|| anyhow::anyhow!("discussion has no project"))?;
            let project = crate::db::projects::get_project(conn, &project_id)?
                .ok_or_else(|| anyhow::anyhow!("project not found"))?;
            Ok((session, project))
        })
        .await
}

/// `GET /api/disc/workspace` — compact current-session + room workspace state.
pub async fn disc_workspace_get(
    State(state): State<AppState>,
    Query(query): Query<DiscWorkspaceQuery>,
) -> Json<ApiResponse<DiscWorkspaceState>> {
    let (source_agent, source_session_id) =
        match required_identity(&query.source_agent, &query.source_session_id) {
            Ok(identity) => identity,
            Err(error) => return Json(ApiResponse::err_coded(ApiErrorCode::Validation, error)),
        };
    let (session, project) = match session_context(&state, source_agent, source_session_id).await {
        Ok(context) => context,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                error.to_string(),
            ))
        }
    };
    let disc_id = session.disc_id.clone();
    let session_pk = session.id;
    let folder_in_project = match query.folder {
        Some(folder) => {
            let roots = local_repo_roots(&project);
            tokio::task::spawn_blocking(move || folder_in_project(roots, &folder))
                .await
                .ok()
                .flatten()
        }
        None => None,
    };
    let query_disc_id = disc_id.clone();
    let result = state
        .db
        .with_read_conn(move |conn| {
            let workspaces =
                crate::db::discussion_workspaces::list_for_discussion(conn, &query_disc_id)?;
            let current = workspaces
                .iter()
                .find(|workspace| workspace.session_pk == Some(session_pk))
                .cloned();
            Ok::<_, anyhow::Error>(DiscWorkspaceState {
                disc_id: query_disc_id,
                session_pk,
                current,
                folder_in_project,
                workspaces,
            })
        })
        .await;
    match result {
        Ok(response) => Json(ApiResponse::ok(response)),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            error.to_string(),
        )),
    }
}

/// `GET /api/discussions/:id/workspaces` — UI-facing room workspace list.
pub async fn discussion_workspaces(
    State(state): State<AppState>,
    AxumPath(disc_id): AxumPath<String>,
) -> Json<ApiResponse<Vec<DiscussionWorkspace>>> {
    let result = state
        .db
        .with_read_conn(move |conn| {
            if crate::db::discussions::get_discussion(conn, &disc_id)?.is_none() {
                anyhow::bail!("discussion not found");
            }
            crate::db::discussion_workspaces::list_visible_for_discussion(conn, &disc_id)
        })
        .await;
    match result {
        Ok(workspaces) => Json(ApiResponse::ok(workspaces)),
        Err(error) if error.to_string().contains("not found") => Json(ApiResponse::err_coded(
            ApiErrorCode::NotFound,
            error.to_string(),
        )),
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Internal,
            error.to_string(),
        )),
    }
}

/// `POST /api/disc/workspace` — validate Git facts and upsert this CLI's row.
pub async fn disc_workspace_set(
    State(state): State<AppState>,
    Json(request): Json<DiscWorkspaceSetRequest>,
) -> Json<ApiResponse<DiscWorkspaceSetResponse>> {
    let (source_agent, source_session_id) =
        match required_identity(&request.source_agent, &request.source_session_id) {
            Ok(identity) => identity,
            Err(error) => return Json(ApiResponse::err_coded(ApiErrorCode::Validation, error)),
        };
    let (session, project) = match session_context(&state, source_agent, source_session_id).await {
        Ok(context) => context,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                error.to_string(),
            ))
        }
    };

    let requested_path = request.workspace_path.clone();
    let project_id = project.id.clone();
    let repo_roots = local_repo_roots(&project);
    let validated = match tokio::task::spawn_blocking(move || {
        validate_workspace(&project_id, repo_roots, &requested_path)
    })
    .await
    {
        Ok(Ok(workspace)) => workspace,
        Ok(Err(error)) => return Json(ApiResponse::err_coded(ApiErrorCode::Validation, error)),
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("workspace validation task failed: {error}"),
            ))
        }
    };

    let task_ref = request
        .task_ref
        .as_deref()
        .map(str::trim)
        .filter(|reference| !reference.is_empty())
        .map(str::to_string);
    let disc_id = session.disc_id.clone();
    let session_pk = session.id;
    let result = state
        .db
        .with_conn(move |conn| {
            // KT-328: a room already served by a backend-owned `managed` worktree
            // must not be re-declared by a CLI — the accepting worker READS that row,
            // it does not overwrite it. Refuse cleanly (→ Conflict) rather than let
            // the UNIQUE canonical_path index throw an opaque constraint error, or
            // create a second external row with no designated teardown authority.
            if let Some(managed) =
                crate::db::discussion_workspaces::get_managed_for_discussion(conn, &disc_id)?
            {
                let owner = managed.task_execution_id.as_deref().unwrap_or("?");
                anyhow::bail!(
                    "workspace is backend-owned (managed) for execution {owner}; \
                     read it via the room workspace list, do not declare it"
                );
            }
            let task_id = if let Some(reference) = task_ref {
                let task = crate::db::planning::get_task(conn, &reference)?
                    .ok_or_else(|| anyhow::anyhow!("planning task not found"))?;
                let belongs_to_scope = task.summary.discussion_ids.contains(&disc_id)
                    || task.summary.project_ids.contains(&validated.project_id);
                if !belongs_to_scope {
                    anyhow::bail!("planning task is not linked to this discussion or project");
                }
                Some(task.summary.id)
            } else {
                None
            };
            let mut blockers = validated.blockers;
            let branch_owner = conn
                .query_row(
                    "SELECT ds.agent_type
                       FROM discussion_workspaces dw
                       LEFT JOIN discussion_sessions ds ON ds.id = dw.session_pk
                      WHERE dw.disc_id = ?1
                        AND dw.project_id = ?2
                        AND dw.branch = ?3
                        AND dw.session_pk IS NOT ?4
                        AND dw.state = 'attached'
                      LIMIT 1",
                    rusqlite::params![
                        &disc_id,
                        &validated.project_id,
                        &validated.branch,
                        session_pk
                    ],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten();
            if let Some(agent_type) = branch_owner {
                blockers.push(DiscWorkspaceBlocker {
                    kind: "branch_checked_out".to_string(),
                    message: format!(
                        "branch {} is also declared by {agent_type} in this discussion",
                        validated.branch
                    ),
                });
            }
            let workspace = crate::db::discussion_workspaces::upsert_external(
                conn,
                &disc_id,
                session_pk,
                task_id.as_deref(),
                &validated.project_id,
                &validated.workspace_path,
                &validated.canonical_path,
                &validated.branch,
                &validated.head_sha,
            )?;
            Ok(DiscWorkspaceSetResponse {
                workspace,
                blockers,
            })
        })
        .await;

    match result {
        Ok(workspace) => Json(ApiResponse::ok(workspace)),
        Err(error) => {
            let message = error.to_string();
            let code = if message.contains("UNIQUE constraint failed")
                || message.contains("another discussion")
                || message.contains("backend-owned")
            {
                ApiErrorCode::Conflict
            } else {
                ApiErrorCode::Validation
            };
            Json(ApiResponse::err_coded(code, message))
        }
    }
}

/// `POST /api/disc/workspace/history-lease` — advisory Git rewrite guard.
pub async fn disc_workspace_history_lease(
    State(state): State<AppState>,
    Json(request): Json<DiscWorkspaceHistoryLeaseRequest>,
) -> Json<ApiResponse<DiscWorkspaceHistoryLeaseResponse>> {
    let (source_agent, source_session_id) =
        match required_identity(&request.source_agent, &request.source_session_id) {
            Ok(identity) => identity,
            Err(error) => return Json(ApiResponse::err_coded(ApiErrorCode::Validation, error)),
        };
    let (session, project) = match session_context(&state, source_agent, source_session_id).await {
        Ok(context) => context,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::NotFound,
                error.to_string(),
            ))
        }
    };
    let action = request.action.trim().to_ascii_lowercase();
    let disc_id = session.disc_id.clone();
    let session_pk = session.id;

    if action == "release" {
        let result = state
            .db
            .with_conn(move |conn| {
                crate::db::discussion_workspaces::release_history_lease(conn, &disc_id, session_pk)
            })
            .await;
        return match result {
            Ok(released) => Json(ApiResponse::ok(DiscWorkspaceHistoryLeaseResponse {
                acquired: false,
                advisory: true,
                lease: None,
                blocker: (!released).then(|| DiscWorkspaceBlocker {
                    kind: "not_held".into(),
                    message: "this session did not hold an active history-rewrite lease".into(),
                }),
            })),
            Err(error) => Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                error.to_string(),
            )),
        };
    }
    if action != "acquire" {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Validation,
            "action must be `acquire` or `release`",
        ));
    }

    let backup_ref = match request
        .backup_ref
        .as_deref()
        .map(str::trim)
        .filter(|value| value.starts_with("refs/kronn-backup/") && value.len() <= 240)
    {
        Some(value) => value.to_string(),
        None => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Validation,
                "acquire requires a backup_ref under refs/kronn-backup/",
            ))
        }
    };

    let lookup_disc_id = disc_id.clone();
    let workspace = match state
        .db
        .with_read_conn(move |conn| {
            crate::db::discussion_workspaces::get_for_session(conn, &lookup_disc_id, session_pk)?
                .ok_or_else(|| {
                    anyhow::anyhow!("declare this session workspace before acquiring a lease")
                })
        })
        .await
    {
        Ok(workspace) => workspace,
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Validation,
                error.to_string(),
            ))
        }
    };
    let workspace_path = match workspace.workspace_path {
        Some(path) if workspace.state == "attached" => path,
        _ => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Validation,
                "the declared workspace is not attached",
            ))
        }
    };
    let project_id = project.id.clone();
    let repo_roots = local_repo_roots(&project);
    let backup_ref_for_git = backup_ref.clone();
    let verified = tokio::task::spawn_blocking(move || {
        let workspace = validate_workspace(&project_id, repo_roots, &workspace_path)?;
        let backup_sha =
            backup_ref_commit(Path::new(&workspace.canonical_path), &backup_ref_for_git)?;
        if backup_sha != workspace.head_sha {
            return Err(format!(
                "backup_ref points to {backup_sha}, not the current HEAD {}; create or refresh it before acquiring the lease",
                workspace.head_sha
            ));
        }
        Ok::<_, String>(workspace)
    })
    .await;
    let verified = match verified {
        Ok(Ok(workspace)) => workspace,
        Ok(Err(error)) => return Json(ApiResponse::err_coded(ApiErrorCode::Validation, error)),
        Err(error) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::Internal,
                format!("history-lease validation task failed: {error}"),
            ))
        }
    };
    if workspace.branch != verified.branch
        || workspace.head_sha.as_deref() != Some(&verified.head_sha)
    {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::Conflict,
            "the worktree branch or HEAD changed since disc_workspace_set; refresh the declaration and backup ref",
        ));
    }

    let result = state
        .db
        .with_conn(move |conn| {
            crate::db::discussion_workspaces::acquire_history_lease(
                conn,
                &disc_id,
                session_pk,
                &backup_ref,
            )
        })
        .await;
    match result {
        Ok(HistoryLeaseAcquire::Acquired(lease)) => {
            Json(ApiResponse::ok(DiscWorkspaceHistoryLeaseResponse {
                acquired: true,
                advisory: true,
                lease: Some(lease),
                blocker: None,
            }))
        }
        Ok(HistoryLeaseAcquire::Blocked(owner)) => {
            let message = format!(
                "history rewrite refused: {} ({}) already holds the advisory lease until {}",
                owner.session_agent_type,
                owner.session_id.as_deref().unwrap_or("unknown session"),
                owner.expires_at
            );
            Json(ApiResponse::ok(DiscWorkspaceHistoryLeaseResponse {
                acquired: false,
                advisory: true,
                lease: Some(owner),
                blocker: Some(DiscWorkspaceBlocker {
                    kind: "history_rewrite_locked".into(),
                    message,
                }),
            }))
        }
        Err(error) => Json(ApiResponse::err_coded(
            ApiErrorCode::Conflict,
            error.to_string(),
        )),
    }
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn git(cwd: &Path, args: &[&str]) {
        let output = crate::core::cmd::git_cmd()
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        );
    }

    fn repository_with_worktree() -> (TempDir, PathBuf, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        let worktree = temp.path().join("worktree");
        std::fs::create_dir(&repo).unwrap();
        git(&repo, &["init"]);
        git(&repo, &["config", "user.email", "tests@kronn.local"]);
        git(&repo, &["config", "user.name", "Kronn Tests"]);
        std::fs::write(repo.join("README.md"), "fixture").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-m", "fixture"]);
        git(
            &repo,
            &[
                "worktree",
                "add",
                "-b",
                "feature/workspace",
                worktree.to_str().unwrap(),
            ],
        );
        (temp, repo, worktree)
    }

    #[test]
    fn a_backup_ref_is_read_as_a_revision_only() {
        let (_temp, _repo, worktree) = repository_with_worktree();
        git(&worktree, &["update-ref", "refs/kronn-backup/one", "HEAD"]);
        let head = git_value(&worktree, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(
            backup_ref_commit(&worktree, "refs/kronn-backup/one").unwrap(),
            head
        );
        assert!(backup_ref_commit(&worktree, "--git-dir").is_err());
        // A branch named after a backup is not one.
        git(&worktree, &["branch", "refs/kronn-backup/two"]);
        assert!(backup_ref_commit(&worktree, "refs/kronn-backup/two").is_err());
    }

    #[test]
    fn identity_rejects_half_empty_and_overlong_values() {
        assert!(required_identity("", "session").is_err());
        assert!(required_identity("Codex", "").is_err());
        assert!(required_identity(&"a".repeat(81), "session").is_err());
        assert_eq!(
            required_identity(" Codex ", " session ").unwrap(),
            ("Codex".into(), "session".into())
        );
    }

    #[test]
    fn validation_reads_registered_worktree_branch_and_head() {
        let (_temp, repo, worktree) = repository_with_worktree();
        let validated = validate_workspace("p1", vec![repo], worktree.to_str().unwrap()).unwrap();
        assert_eq!(validated.project_id, "p1");
        assert_eq!(validated.branch, "feature/workspace");
        assert_eq!(validated.head_sha.len(), 40);
        assert_eq!(
            PathBuf::from(validated.canonical_path),
            worktree.canonicalize().unwrap()
        );
        assert!(validated.blockers.is_empty());
    }

    #[test]
    fn validation_reports_dirty_workspace_as_a_structured_blocker() {
        let (_temp, repo, worktree) = repository_with_worktree();
        std::fs::write(worktree.join("dirty.txt"), "uncommitted").unwrap();

        let validated = validate_workspace("p1", vec![repo], worktree.to_str().unwrap()).unwrap();

        assert_eq!(validated.blockers.len(), 1);
        assert_eq!(validated.blockers[0].kind, "dirty");
        assert!(validated.blockers[0].message.contains("1 uncommitted"));
    }

    #[test]
    fn validation_rejects_a_worktree_from_an_unlinked_repository() {
        let (_temp, _repo, worktree) = repository_with_worktree();
        let other = tempfile::tempdir().unwrap();
        git(other.path(), &["init"]);
        let error = validate_workspace(
            "p1",
            vec![other.path().to_path_buf()],
            worktree.to_str().unwrap(),
        )
        .unwrap_err();
        assert!(error.contains("does not belong"));
    }

    /// KT-2084 — a FIFO at another worktree's `locked`: the declaration answers at once and is
    /// refused, never taken for "not registered".
    #[cfg(unix)] // FIFO made with libc::mkfifo
    #[test]
    fn a_fifo_in_another_registration_keeps_the_validation_bounded() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::OpenOptionsExt;
        let (temp, repo, worktree) = repository_with_worktree();
        let other = temp.path().join("other");
        git(
            &repo,
            &["worktree", "add", "-b", "other", other.to_str().unwrap()],
        );
        let pipe = repo.join(".git/worktrees/other/locked");
        let c = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: mkfifo(3) on a NUL-terminated path inside the test's folder.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = sent.send(validate_workspace(
                "p1",
                vec![repo],
                worktree.to_str().unwrap(),
            ));
        });

        let outcome = received.recv_timeout(std::time::Duration::from_secs(20));

        // Held read-write the FIFO lets every pending open through, removed no later open
        // waits on it, closed every reader reads an end of file: a blocked git stops.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&pipe);
        let _ = std::fs::remove_file(&pipe);
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(held);
        let outcome = outcome.expect("the validation did not return");
        assert!(
            outcome
                .as_ref()
                .is_err_and(|error| error.contains("locked")),
            "{:?}",
            outcome.map(|validated| validated.branch)
        );
    }

    /// KT-2084 — a FIFO named `.gitignore` in the worktree: the declaration answers within the
    /// git time bound, with an error that names it.
    #[cfg(unix)] // FIFO made with libc::mkfifo
    #[test]
    fn a_fifo_gitignore_keeps_the_declaration_within_its_bound() {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::OpenOptionsExt;
        let (_temp, repo, worktree) = repository_with_worktree();
        let pipe = worktree.join(".gitignore");
        let c = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
        // SAFETY: mkfifo(3) on a NUL-terminated path inside the test's folder.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
        let (sent, received) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            crate::core::lane_git::snapshot::set_timeout_for_tests(Some(
                std::time::Duration::from_secs(2),
            ));
            let _ = sent.send(validate_workspace(
                "p1",
                vec![repo],
                worktree.to_str().unwrap(),
            ));
        });

        let outcome = received.recv_timeout(std::time::Duration::from_secs(30));

        let held = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&pipe);
        let _ = std::fs::remove_file(&pipe);
        std::thread::sleep(std::time::Duration::from_millis(50));
        drop(held);
        let outcome = outcome.expect("the declaration did not return within its bound");
        assert!(
            outcome
                .as_ref()
                .is_err_and(|error| error.contains("timeout")),
            "{:?}",
            outcome.map(|validated| validated.branch)
        );
    }

    /// KT-2084 — a registration naming a folder of the checkout through a link that leads out
    /// of it names no worktree: the folder the link reaches is never listed. A link that stays
    /// inside the checkout is resolved there.
    #[cfg(unix)] // symlink made through std::os::unix
    #[test]
    fn a_registered_path_through_a_link_out_of_the_checkout_is_not_listed() {
        let (temp, repo, _worktree) = repository_with_worktree();
        let repo = repo.canonicalize().unwrap();
        let outside = temp.path().canonicalize().unwrap().join("outside");
        std::fs::create_dir_all(outside.join("x")).unwrap();
        std::fs::create_dir_all(repo.join("real/y")).unwrap();
        std::fs::create_dir_all(repo.join("lanes")).unwrap();
        std::os::unix::fs::symlink(&outside, repo.join("lanes/out")).unwrap();
        std::os::unix::fs::symlink(repo.join("real"), repo.join("lanes/in")).unwrap();
        let gitdir = repo.join(".git/worktrees/worktree/gitdir");

        std::fs::write(&gitdir, format!("{}/lanes/out/x/.git\n", repo.display())).unwrap();
        let through_out = registered_worktrees(&repo).unwrap();
        std::fs::write(&gitdir, format!("{}/lanes/in/y/.git\n", repo.display())).unwrap();
        let through_in = registered_worktrees(&repo).unwrap();

        assert!(!through_out.contains(&outside.join("x")), "{through_out:?}");
        assert!(through_in.contains(&repo.join("real/y")), "{through_in:?}");
    }
}
