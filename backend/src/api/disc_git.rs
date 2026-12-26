//! Discussion-scoped Git Operations — git status, diff, commit, push, worktree lock/unlock, exec.

use axum::{
    extract::{Path, Query, State},
    Json,
};

use crate::models::*;
use crate::AppState;

// ═══════════════════════════════════════════════════════════════════════════════
// Discussion-scoped Git Operations
// ═══════════════════════════════════════════════════════════════════════════════

/// KT-1645 — release the worktree of a finished review discussion.
///
/// A review worktree is disposable once the review is over, and every review
/// creates one, so they would otherwise pile up against the worktree cap. The
/// checkout is removed only when that loses nothing (detached, clean, every
/// commit reachable: [`crate::core::worktree::release_review_worktree`]) and no
/// agent is running in it; then the discussion's pointer to it is cleared, so a
/// later run is refused rather than started in the main checkout. Anything else
/// is left in place and reported.
pub async fn release_review_worktree(
    db: &crate::db::Database,
    discussion_id: &str,
) -> crate::core::worktree::ReviewRelease {
    use crate::core::worktree::{ReviewRelease, REVIEW_WORKSPACE_MODE};

    let id = discussion_id.to_string();
    let found = db
        .with_conn(move |conn| {
            let Some(disc) = crate::db::discussions::get_discussion(conn, &id)? else {
                return Ok(None);
            };
            if !disc.archived || disc.workspace_mode != REVIEW_WORKSPACE_MODE {
                return Ok(None);
            }
            let (Some(workspace), Some(project_id)) = (disc.workspace_path, disc.project_id) else {
                return Ok(None);
            };
            let running = crate::db::agent_dispatch::find_active_for_discussion(conn, &id)?;
            let project = crate::db::projects::get_project(conn, &project_id)?;
            Ok(Some((
                workspace,
                project.map(|p| p.path),
                running.is_some(),
            )))
        })
        .await;
    let (workspace, project_path, running) = match found {
        Ok(Some(found)) => found,
        Ok(None) => return ReviewRelease::Kept("not a review with a worktree".to_string()),
        Err(error) => return ReviewRelease::Kept(format!("DB error: {error}")),
    };
    if running {
        return ReviewRelease::Kept("an agent is still running in it".to_string());
    }
    let Some(project_path) = project_path else {
        return ReviewRelease::Kept("its project is gone".to_string());
    };

    let resolved = crate::core::scanner::resolve_host_path(&project_path);
    let outcome = tokio::task::spawn_blocking({
        let workspace = workspace.clone();
        move || crate::core::worktree::release_review_worktree(&resolved, &workspace)
    })
    .await
    .map_err(|error| format!("release task failed: {error}"))
    .and_then(|outcome| outcome);
    match outcome {
        Ok(ReviewRelease::Removed) => {
            let id = discussion_id.to_string();
            if let Err(error) = db
                .with_conn(move |conn| {
                    crate::db::discussions::clear_discussion_workspace(conn, &id)
                })
                .await
            {
                tracing::warn!(
                    "review {discussion_id}: worktree removed but its pointer was not cleared: {error}"
                );
            }
            ReviewRelease::Removed
        }
        Ok(kept) => {
            tracing::info!("review {discussion_id}: worktree kept ({kept:?})");
            kept
        }
        Err(error) => {
            tracing::warn!("review {discussion_id}: worktree not released: {error}");
            ReviewRelease::Kept(error)
        }
    }
}

/// KT-1645 — release the worktrees of every archived review that still has one
/// (archived before this ran, or kept at the time because an agent was live).
/// Returns how many were removed.
pub async fn sweep_archived_review_worktrees(db: &crate::db::Database) -> usize {
    sweep_archived_reviews(db, None).await
}

/// A launch may release archived reviews in its own project only. The
/// periodic sweep visits all projects. Both recheck activity before release.
pub(crate) async fn sweep_archived_reviews(
    db: &crate::db::Database,
    project_id: Option<&str>,
) -> usize {
    let project_id = project_id.map(str::to_owned);
    let ids = match db
        .with_conn(move |conn| {
            crate::db::discussions::archived_review_ids_with_workspace(conn, project_id.as_deref())
        })
        .await
    {
        Ok(ids) => ids,
        Err(error) => {
            tracing::warn!("review worktree sweep: {error}");
            return 0;
        }
    };
    let mut removed = 0;
    for id in ids {
        if release_review_worktree(db, &id).await == crate::core::worktree::ReviewRelease::Removed {
            removed += 1;
        }
    }
    removed
}

/// The GitHub variables a process started for this discussion's project gets
/// (empty when the project is not connected or there is none).
async fn discussion_github_env(state: &AppState, discussion_id: &str) -> Vec<(String, String)> {
    let did = discussion_id.to_string();
    let project_id = state
        .db
        .with_read_conn(move |conn| {
            Ok(crate::db::discussions::get_discussion(conn, &did)?.and_then(|d| d.project_id))
        })
        .await
        .ok()
        .flatten();
    crate::core::github_connection::env_for_launch(project_id.as_deref()).await
}

/// Resolve the working directory for a discussion.
/// Returns (work_dir, project_path) — work_dir is the worktree path if isolated, else project path.
async fn resolve_discussion_work_dir(
    state: &AppState,
    discussion_id: &str,
    workspace_id: Option<&str>,
) -> Result<(std::path::PathBuf, String), String> {
    if let Some(workspace_id) = workspace_id {
        let did = discussion_id.to_string();
        let wid = workspace_id.to_string();
        let (workspace, project) = state
            .db
            .with_read_conn(move |conn| {
                let workspace =
                    crate::db::discussion_workspaces::get_visible_for_discussion(conn, &did, &wid)?
                        .ok_or_else(|| anyhow::anyhow!("Workspace not found in this discussion"))?;
                let project = crate::db::projects::get_project(conn, &workspace.project_id)?
                    .ok_or_else(|| anyhow::anyhow!("Project not found"))?;
                Ok((workspace, project))
            })
            .await
            .map_err(|error| format!("DB error: {error}"))?;
        if workspace.state != "attached" {
            return Err(format!("Workspace is {}", workspace.state));
        }
        let path = workspace
            .canonical_path
            .or(workspace.workspace_path)
            .ok_or_else(|| "Workspace has no attached path".to_string())?;
        let resolved = crate::core::scanner::resolve_host_path(&path);
        if !resolved.exists() {
            return Err(format!("Worktree path not found: {}", resolved.display()));
        }
        return Ok((resolved, project.path));
    }

    let did = discussion_id.to_string();
    let disc = state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &did))
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let disc = disc.ok_or_else(|| "Discussion not found".to_string())?;

    let project_id = disc
        .project_id
        .ok_or_else(|| "Discussion has no project".to_string())?;

    let pid = project_id.clone();
    let project = state
        .db
        .with_conn(move |conn| crate::db::projects::get_project(conn, &pid))
        .await
        .map_err(|e| format!("DB error: {}", e))?;
    let project = project.ok_or_else(|| "Project not found".to_string())?;

    if let Some(ref wp) = disc.workspace_path {
        let resolved = crate::core::scanner::resolve_host_path(wp);
        if !resolved.exists() {
            return Err(format!("Worktree path not found: {}", resolved.display()));
        }
        Ok((resolved, project.path))
    } else {
        let resolved = crate::core::scanner::resolve_host_path(&project.path);
        if !resolved.exists() {
            return Err(format!("Project path not found: {}", resolved.display()));
        }
        Ok((resolved, project.path))
    }
}

/// The only branch a push or PR from this discussion's checkout may carry (KT-2100): its
/// worktree's own. `None` is the owner's checkout or a declared one; `Err` is a worktree with
/// no branch to push (a detached review).
async fn discussion_push_branch(
    state: &AppState,
    discussion_id: &str,
    workspace_id: Option<&str>,
) -> Result<Option<String>, String> {
    let did = discussion_id.to_string();
    let wid = workspace_id.map(str::to_string);
    let rule = state
        .db
        .with_read_conn(move |conn| {
            if let Some(wid) = wid {
                let workspace =
                    crate::db::discussion_workspaces::get_visible_for_discussion(conn, &did, &wid)?
                        .ok_or_else(|| anyhow::anyhow!("Workspace not found in this discussion"))?;
                let paths = [&workspace.canonical_path, &workspace.workspace_path];
                return Ok(PushBranchRule::Workspace {
                    managed: workspace.ownership == "managed",
                    branch: workspace.branch,
                    checkout: read_checkout(conn, paths.into_iter().flatten()),
                });
            }
            let disc = crate::db::discussions::get_discussion(conn, &did)?
                .ok_or_else(|| anyhow::anyhow!("Discussion not found"))?;
            Ok(PushBranchRule::Primary {
                review: disc.workspace_mode == crate::core::worktree::REVIEW_WORKSPACE_MODE,
                checkout: read_checkout(conn, disc.workspace_path.iter()),
                workspace_path: disc.workspace_path,
                branch: disc.worktree_branch,
            })
        })
        .await
        .map_err(|error| format!("DB error: {error}"))?;
    rule.own_branch()
}

use crate::db::discussion_workspaces::CheckoutRecord;

/// Kronn's record of the first of `paths` it has one of.
fn read_checkout<'a>(
    conn: &rusqlite::Connection,
    paths: impl Iterator<Item = &'a String>,
) -> CheckoutRecord {
    let mut record = CheckoutRecord::default();
    for path in paths {
        let found =
            crate::db::discussion_workspaces::checkout_record(conn, std::path::Path::new(path));
        record.kronn_made |= found.kronn_made;
        record.branch = record.branch.or(found.branch);
    }
    record
}

/// What Kronn's records say about the checkout a push leaves from.
#[derive(Debug)]
enum PushBranchRule {
    Workspace {
        managed: bool,
        branch: String,
        checkout: CheckoutRecord,
    },
    Primary {
        review: bool,
        workspace_path: Option<String>,
        branch: Option<String>,
        checkout: CheckoutRecord,
    },
}

impl PushBranchRule {
    fn own_branch(self) -> Result<Option<String>, String> {
        const NONE: &str = "This worktree has no branch of its own to push";
        let non_empty = |branch: Option<String>| branch.filter(|branch| !branch.is_empty());
        match self {
            Self::Workspace {
                managed: true,
                branch,
                ..
            } => non_empty(Some(branch)).map(Some).ok_or_else(|| NONE.into()),
            // A declared row's branch was read from the checkout's `HEAD`: Kronn's own record
            // of a checkout it made wins, and a Kronn checkout with none pushes nothing.
            Self::Workspace { checkout, .. } => match checkout {
                CheckoutRecord {
                    branch: Some(branch),
                    ..
                } => Ok(Some(branch)),
                CheckoutRecord {
                    kronn_made: true, ..
                } => Err(NONE.into()),
                CheckoutRecord { .. } => Ok(None),
            },
            Self::Primary {
                workspace_path: None,
                ..
            } => Ok(None),
            Self::Primary { review: true, .. } => Err(NONE.into()),
            Self::Primary {
                branch, checkout, ..
            } => match non_empty(branch).or(checkout.branch) {
                Some(branch) => Ok(Some(branch)),
                None if checkout.kronn_made => Err(NONE.into()),
                None => Ok(None),
            },
        }
    }
}

async fn selected_workspace_context(
    state: &AppState,
    discussion_id: &str,
    workspace_id: &str,
) -> Result<
    (
        crate::db::discussion_workspaces::DiscussionWorkspace,
        Project,
        Option<TaskExecution>,
        Option<TaskExecutionDelivery>,
    ),
    String,
> {
    let did = discussion_id.to_string();
    let wid = workspace_id.to_string();
    state
        .db
        .with_read_conn(move |conn| {
            let workspace =
                crate::db::discussion_workspaces::get_visible_for_discussion(conn, &did, &wid)?
                    .ok_or_else(|| anyhow::anyhow!("Workspace not found in this discussion"))?;
            let project = crate::db::projects::get_project(conn, &workspace.project_id)?
                .ok_or_else(|| anyhow::anyhow!("Project not found"))?;
            let execution = workspace
                .task_execution_id
                .as_deref()
                .map(|id| crate::db::orchestration::get_task_execution(conn, id))
                .transpose()?
                .flatten();
            let delivery = workspace
                .task_execution_id
                .as_deref()
                .map(|id| crate::db::worker_deliveries::list_deliveries(conn, id))
                .transpose()?
                .and_then(|items| items.into_iter().last());
            Ok((workspace, project, execution, delivery))
        })
        .await
        .map_err(|error| format!("DB error: {error}"))
}

fn workspace_provenance(
    workspace: &crate::db::discussion_workspaces::DiscussionWorkspace,
    execution: Option<&TaskExecution>,
    state: &str,
) -> GitWorkspaceProvenance {
    GitWorkspaceProvenance {
        workspace_id: Some(workspace.id.clone()),
        ownership: workspace.ownership.clone(),
        state: state.to_string(),
        path: workspace.workspace_path.clone(),
        branch: workspace.branch.clone(),
        base_sha: workspace.base_sha.clone(),
        head_sha: execution
            .and_then(|item| item.candidate_target_sha.clone())
            .or_else(|| workspace.head_sha.clone()),
        integrated_sha: execution.and_then(|item| item.integrated_sha.clone()),
        task_execution_id: workspace.task_execution_id.clone(),
        task_reference: workspace.task_reference.clone(),
    }
}

async fn status_for_selected_workspace(
    state: &AppState,
    discussion_id: &str,
    workspace_id: &str,
    commit_offset: u32,
    commit_limit: u32,
) -> Result<GitStatusResponse, String> {
    let (workspace, project, execution, delivery) =
        selected_workspace_context(state, discussion_id, workspace_id).await?;
    let checkout = workspace
        .canonical_path
        .as_deref()
        .map(crate::core::scanner::resolve_host_path);
    let attached =
        workspace.state == "attached" && checkout.as_ref().is_some_and(|path| path.exists());
    let effective_state = if attached {
        "attached"
    } else if workspace.state == "attached" {
        "missing"
    } else {
        workspace.state.as_str()
    };
    let repo = if attached {
        checkout.expect("attached workspace checked above")
    } else {
        crate::core::scanner::resolve_host_path(&project.path)
    };
    if !repo.exists() {
        return Err(format!("Project path not found: {}", repo.display()));
    }

    if attached {
        git_allowed_in(&repo)?;
    }
    let github_env = crate::core::github_connection::env_for_launch(Some(&project.id)).await;
    // Every git off the runtime, each within its time bound (KT-2084).
    let delivered_head = delivery.as_ref().map(|item| item.head_sha.clone());
    let (recorded_head, base_sha) = (workspace.head_sha.clone(), workspace.base_sha.clone());
    let looked_at = repo.clone();
    let (mut status, head, range) = tokio::task::spawn_blocking(move || {
        let repo = looked_at;
        let live_head = attached
            .then(|| crate::core::worktree::resolve_commit(&repo, "HEAD").ok())
            .flatten();
        let head = delivered_head.or(live_head).or(recorded_head);
        let status = if base_sha.is_some() && head.is_some() {
            super::git_ops::run_git_status_without_commit_evidence(&repo, &github_env)?
        } else {
            super::git_ops::run_git_status_page(&repo, commit_offset, commit_limit, &github_env)?
        };
        let range = match (base_sha.as_deref(), head.as_deref()) {
            (Some(base), Some(head)) => Some(super::git_ops::run_git_range_page(
                &repo,
                base,
                head,
                commit_offset,
                commit_limit,
            )?),
            _ => None,
        };
        Ok::<_, String>((status, head, range))
    })
    .await
    .unwrap_or_else(|error| Err(format!("Task failed: {error}")))?;
    status.workspace = Some(workspace_provenance(
        &workspace,
        execution.as_ref(),
        effective_state,
    ));
    if let Some(provenance) = status.workspace.as_mut() {
        provenance.head_sha = head.clone();
    }
    status.branch = workspace.branch.clone();
    status.is_default_branch = status.branch == status.default_branch;

    if let Some((files, commits, total, truncated)) = range {
        status.committed_files = files;
        status.commits = commits;
        status.commits_total = total;
        status.commits_offset = commit_offset;
        status.commits_truncated = truncated;
        status.ahead = total;
    }
    if !attached {
        status.files.clear();
        status.behind = 0;
        status.has_upstream = false;
        status.upstream = None;
        status.pr_url = None;
    }
    if status.files.is_empty() && status.committed_files.is_empty() {
        status.empty_reason = Some(if effective_state == "attached" {
            "Workspace clean: no discussion-attributable file change.".to_string()
        } else {
            format!(
                "Workspace {effective_state}: the checkout is no longer available and its durable commit range contains no file change."
            )
        });
    }
    Ok(status)
}

#[derive(Debug, Default, serde::Deserialize)]
pub struct DiscWorkspaceSelection {
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub commit_offset: u32,
    #[serde(default = "default_disc_git_commit_limit")]
    pub commit_limit: u32,
}

fn default_disc_git_commit_limit() -> u32 {
    super::git_ops::GIT_COMMIT_PAGE_DEFAULT
}

#[derive(Debug, serde::Deserialize)]
pub struct DiscGitDiffQuery {
    pub path: String,
    #[serde(default)]
    pub committed: Option<bool>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct DiscGitCommitRequest {
    pub files: Vec<String>,
    pub message: String,
    #[serde(default)]
    pub amend: bool,
    #[serde(default)]
    pub sign: bool,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
pub struct DiscCreatePrRequest {
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default = "default_disc_pr_base")]
    pub base: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

fn default_disc_pr_base() -> String {
    "main".into()
}

/// KT-1745: Kronn runs git in a worker's worktree only when it is the one git
/// registered and its `.git` pointer still says so. When it is not, the panel
/// says why, instead of showing an empty answer as if the workspace were clean.
pub fn git_allowed_in(dir: &std::path::Path) -> Result<(), String> {
    crate::core::lane_git::LaneGit::resolve(dir)
        .map(|_| ())
        .map_err(|reason| {
            format!(
                "Kronn does not run git in this workspace, so nothing is shown for it: {reason}"
            )
        })
}

#[derive(Debug, serde::Deserialize)]
pub struct DiscExecRequest {
    pub command: String,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

/// GET /api/discussions/:id/git-status
pub async fn disc_git_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<DiscWorkspaceSelection>,
) -> Json<ApiResponse<GitStatusResponse>> {
    if let Some(workspace_id) = query.workspace_id.as_deref() {
        return match status_for_selected_workspace(
            &state,
            &id,
            workspace_id,
            query.commit_offset,
            query.commit_limit,
        )
        .await
        {
            Ok(status) => Json(ApiResponse::ok(status)),
            Err(error) => Json(ApiResponse::err_coded(ApiErrorCode::DiscGitStatus, error)),
        };
    }
    let (work_dir, _) =
        match resolve_discussion_work_dir(&state, &id, query.workspace_id.as_deref()).await {
            Ok(v) => v,
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::DiscGitWorkspace, e)),
        };
    if let Err(reason) = git_allowed_in(&work_dir) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitUnavailable,
            reason,
        ));
    }
    let display_path = work_dir.to_string_lossy().to_string();
    let status_dir = work_dir;
    let commit_offset = query.commit_offset;
    let commit_limit = query.commit_limit;
    let github_env = discussion_github_env(&state, &id).await;

    let result = tokio::task::spawn_blocking(move || {
        let status = super::git_ops::run_git_status_page(
            &status_dir,
            commit_offset,
            commit_limit,
            &github_env,
        )?;
        // Off the runtime too (KT-2084).
        let head = crate::core::worktree::resolve_commit(&status_dir, "HEAD").ok();
        Ok((status, head))
    })
    .await
    .unwrap_or_else(|e| Err(format!("Task failed: {}", e)));

    match result {
        Ok((mut status, head)) => {
            status.workspace = Some(GitWorkspaceProvenance {
                workspace_id: None,
                ownership: "direct".to_string(),
                state: "attached".to_string(),
                path: Some(display_path),
                branch: status.branch.clone(),
                base_sha: None,
                head_sha: head,
                integrated_sha: None,
                task_execution_id: None,
                task_reference: None,
            });
            if status.files.is_empty() && status.committed_files.is_empty() {
                status.empty_reason = Some(
                    "Direct workspace clean. No declared baseline exists to attribute earlier commits to this discussion."
                        .to_string(),
                );
            }
            Json(ApiResponse::ok(status))
        }
        Err(e) => Json(ApiResponse::err_coded(ApiErrorCode::DiscGitStatus, e)),
    }
}

/// `work`, which runs git or reads the checkout, on a blocking thread (KT-2084): a git that
/// waits holds that thread until its time bound, never a thread of the async runtime.
async fn off_runtime<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| Err(format!("Task failed: {e}")))
}

/// GET /api/discussions/:id/git-diff?path=...
pub async fn disc_git_diff(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<DiscGitDiffQuery>,
) -> Json<ApiResponse<GitDiffResponse>> {
    if query.path.contains("..") {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitPath,
            "Invalid path",
        ));
    }

    if query.committed.unwrap_or(false) {
        if let Some(workspace_id) = query.workspace_id.as_deref() {
            let context = selected_workspace_context(&state, &id, workspace_id).await;
            let (workspace, project, _execution, delivery) = match context {
                Ok(context) => context,
                Err(error) => {
                    return Json(ApiResponse::err_coded(
                        ApiErrorCode::DiscGitWorkspace,
                        error,
                    ))
                }
            };
            let head = delivery
                .as_ref()
                .map(|item| item.head_sha.as_str())
                .or(workspace.head_sha.as_deref());
            if let (Some(base), Some(head)) = (workspace.base_sha.as_deref(), head) {
                let repo = crate::core::scanner::resolve_host_path(&project.path);
                let (base, head, path) = (base.to_string(), head.to_string(), query.path.clone());
                let diff = off_runtime(move || {
                    super::git_ops::run_git_diff_range(&repo, &base, &head, &path)
                })
                .await;
                return match diff {
                    Ok(diff) => Json(ApiResponse::ok(diff)),
                    Err(error) => Json(ApiResponse::err_coded(ApiErrorCode::DiscGitDiff, error)),
                };
            }
        }
    }

    let (work_dir, _) =
        match resolve_discussion_work_dir(&state, &id, query.workspace_id.as_deref()).await {
            Ok(v) => v,
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::DiscGitWorkspace, e)),
        };

    let file_path = query.path.clone();
    let committed = query.committed.unwrap_or(false);
    let result = tokio::task::spawn_blocking(move || {
        if committed {
            super::git_ops::run_git_diff_committed(&work_dir, &file_path)
        } else {
            super::git_ops::run_git_diff(&work_dir, &file_path)
        }
    })
    .await
    .unwrap_or_else(|e| Err(format!("Task failed: {}", e)));

    match result {
        Ok(diff) => Json(ApiResponse::ok(diff)),
        Err(e) => Json(ApiResponse::err_coded(ApiErrorCode::DiscGitDiff, e)),
    }
}

/// POST /api/discussions/:id/git-commit
pub async fn disc_git_commit(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<DiscGitCommitRequest>,
) -> Json<ApiResponse<GitCommitResponse>> {
    if req.files.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitFiles,
            "No files specified",
        ));
    }
    if req.message.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitMessage,
            "Commit message is required",
        ));
    }
    for f in &req.files {
        if f.contains("..") {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitPath,
                format!("Invalid file path: {}", f),
            ));
        }
    }

    let (work_dir, _) =
        match resolve_discussion_work_dir(&state, &id, req.workspace_id.as_deref()).await {
            Ok(v) => v,
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::DiscGitWorkspace, e)),
        };

    let files = req.files.clone();
    let message = req.message.clone();
    let amend = req.amend;
    let sign = req.sign;
    let result = tokio::task::spawn_blocking(move || {
        super::git_ops::run_git_commit(&work_dir, &files, &message, amend, sign)
    })
    .await
    .unwrap_or_else(|e| Err(format!("Task failed: {}", e)));

    match result {
        Ok(resp) => Json(ApiResponse::ok(resp)),
        Err(e) => Json(ApiResponse::err_coded(ApiErrorCode::DiscGitCommit, e)),
    }
}

/// POST /api/discussions/:id/git-push
pub async fn disc_git_push(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<DiscWorkspaceSelection>,
) -> Json<ApiResponse<GitPushResponse>> {
    let (work_dir, _) =
        match resolve_discussion_work_dir(&state, &id, req.workspace_id.as_deref()).await {
            Ok(v) => v,
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::DiscGitWorkspace, e)),
        };

    let own_branch = match discussion_push_branch(&state, &id, req.workspace_id.as_deref()).await {
        Ok(v) => v,
        Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::DiscGitBranch, e)),
    };
    let github_env = discussion_github_env(&state, &id).await;
    let result = tokio::task::spawn_blocking(move || {
        super::git_ops::run_git_push_own_branch(&work_dir, &github_env, own_branch.as_deref())
    })
    .await
    .unwrap_or_else(|e| Err(format!("Task failed: {}", e)));

    match result {
        Ok(resp) => Json(ApiResponse::ok(resp)),
        Err(e) => Json(ApiResponse::err_coded(ApiErrorCode::DiscGitPush, e)),
    }
}

/// POST /api/discussions/:id/exec
/// POST /api/discussions/:id/worktree-unlock
/// Removes the worktree to free the branch for user checkout/testing.
/// Keeps the branch and all commits intact.
pub async fn worktree_unlock(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<String>> {
    let disc = match state
        .db
        .with_conn({
            let did = id.clone();
            move |conn| crate::db::discussions::get_discussion(conn, &did)
        })
        .await
    {
        Ok(Some(d)) => d,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionMissing,
                "Discussion not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionReadFailed,
                format!("DB error: {}", e),
            ))
        }
    };

    // KT-1645 — a review has no branch to re-lock, and without its worktree its
    // agent would have only the project's main checkout left.
    if disc.workspace_mode == crate::core::worktree::REVIEW_WORKSPACE_MODE {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitReview,
            "A review's worktree cannot be unlocked: delete the discussion to remove it",
        ));
    }

    let wp = match &disc.workspace_path {
        Some(p) if crate::core::worktree::is_worktree_path(std::path::Path::new(p)) => p.clone(),
        Some(_) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitNotWorktree,
                "Workspace is not a worktree",
            ))
        }
        None => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitNoWorktree,
                "No worktree to unlock",
            ))
        }
    };

    let pid = match &disc.project_id {
        Some(p) => p.clone(),
        None => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitNoProject,
                "No project associated",
            ))
        }
    };

    let project_path = state
        .db
        .with_conn(move |conn| {
            let p = crate::db::projects::get_project(conn, &pid)?;
            Ok(p.map(|p| p.path).unwrap_or_default())
        })
        .await
        .unwrap_or_default();

    if project_path.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::ProjectMissing,
            "Project not found",
        ));
    }

    let repo_path = crate::core::scanner::resolve_host_path(&project_path);

    // Remove worktree but keep the branch
    let removed = off_runtime(move || {
        crate::core::worktree::remove_discussion_worktree(&repo_path, &wp, None)
    })
    .await;
    if let Err(e) = removed {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitUnlock,
            format!("Failed to unlock: {}", e),
        ));
    }

    // Clear workspace_path in DB (worktree_branch stays so we can re-lock later)
    let did = disc.id.clone();
    let _ = state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE discussions SET workspace_path = NULL WHERE id = ?1",
                rusqlite::params![did],
            )?;
            Ok(())
        })
        .await;

    let branch = disc.worktree_branch.unwrap_or_default();
    tracing::info!(
        "Unlocked worktree for discussion '{}', branch {} is free",
        disc.title,
        branch
    );
    Json(ApiResponse::ok(format!(
        "Branch {} unlocked — you can now checkout it in your repo",
        branch
    )))
}

/// POST /api/discussions/:id/worktree-lock
/// Re-creates the worktree for the discussion branch.
/// Fails if the branch is still checked out in the main repo.
pub async fn worktree_lock(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<String>> {
    // KT-2209 — one re-attach per discussion at a time, never beside a
    // dispatch provisioning it or a batch delete removing it.
    let _provisioning = crate::core::worktree::ProvisioningLock::acquire(&id).await;
    let disc = match state
        .db
        .with_conn({
            let did = id.clone();
            move |conn| crate::db::discussions::get_discussion(conn, &did)
        })
        .await
    {
        Ok(Some(d)) => d,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionMissing,
                "Discussion not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionReadFailed,
                format!("DB error: {}", e),
            ))
        }
    };

    if disc.workspace_path.is_some() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitLocked,
            "Worktree already locked",
        ));
    }

    let branch = match &disc.worktree_branch {
        Some(b) => b.clone(),
        None => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitNoBranch,
                "No branch associated with this discussion",
            ))
        }
    };

    let pid = match &disc.project_id {
        Some(p) => p.clone(),
        None => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitNoProject,
                "No project associated",
            ))
        }
    };

    let project = match state
        .db
        .with_conn(move |conn| crate::db::projects::get_project(conn, &pid))
        .await
    {
        Ok(Some(p)) => p,
        _ => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::ProjectMissing,
                "Project not found",
            ))
        }
    };

    let repo_path = crate::core::scanner::resolve_host_path(&project.path);

    let reattached = off_runtime({
        let (name, title) = (
            project.name.clone(),
            crate::core::worktree::discussion_worktree_slug(
                &disc.title,
                disc.worktree_branch.as_deref(),
            ),
        );
        move || crate::core::worktree::reattach_worktree(&repo_path, &name, &title, &branch)
    })
    .await;
    match reattached {
        Ok(info) => {
            let did = disc.id.clone();
            let wp = info.path.clone();
            let wb = info.branch.clone();
            let _ = state
                .db
                .with_conn(move |conn| {
                    crate::db::discussions::update_discussion_workspace(conn, &did, &wp, &wb)
                })
                .await;
            tracing::info!(
                "Re-locked worktree for discussion '{}': {}",
                disc.title,
                info.path
            );
            Json(ApiResponse::ok(format!(
                "Worktree re-created at {}",
                info.path
            )))
        }
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitLock,
            format!("Failed to lock: {}", e),
        )),
    }
}

// ── Test mode (user-facing wrapper around unlock/lock + main-repo checkout) ──
//
// The two endpoints below orchestrate the existing `worktree_unlock` /
// `worktree_lock` handlers with a `git checkout` in the main repo, so a
// non-dev user can "try the AI's version in my IDE" and "come back to
// where I was" in two clicks. Preflights:
//   1. worktree dirty  → block (would lose agent's changes if unlocked)
//   2. main repo dirty → require opt-in stash OR block
//   3. detached HEAD   → warn (no block — user confirmed via `force`)
// On error at any step we rollback (re-lock + pop stash) so the user is
// never left in a half-switched state.

#[derive(serde::Deserialize, Default)]
pub struct TestModeEnterRequest {
    /// If the main repo has uncommitted changes, stash them under
    /// `kronn:auto-<disc_id>` so the checkout can proceed. `exit` pops
    /// this stash back. Without this flag (default false) we refuse.
    #[serde(default)]
    pub stash_dirty: bool,
    /// Acknowledge the detached-HEAD warning and proceed anyway. Has no
    /// effect when the repo is on a named branch.
    #[serde(default)]
    pub force: bool,
}

#[derive(serde::Serialize)]
pub struct TestModeEnterResponse {
    pub previous_branch: String,
    pub tested_branch: String,
    pub stashed: bool,
    pub was_detached: bool,
}

/// Envelope wrapping either a successful enter or a structured preflight
/// blocker. The UI matches on the structured kind to offer a commit
/// or a stash dialog without parsing free-form error strings.
#[derive(serde::Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum TestModeEnterResult {
    Ok(TestModeEnterResponse),
    Blocked(TestModeBlocker),
}

#[derive(serde::Serialize)]
pub struct TestModeExitResponse {
    pub restored_branch: String,
    pub unstashed: bool,
    pub worktree_restored: bool,
    /// Non-fatal warning surfaced to the UI when something post-checkout
    /// went sideways (e.g. stash pop conflicted). The exit itself
    /// succeeded — the user is back on `restored_branch`, test_mode
    /// fields are cleared in the DB — but the operator may need to
    /// `git stash list` / `git stash pop` manually. `None` on the
    /// happy path. This used to travel as an error response,
    /// which made the frontend think the entire exit had failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(serde::Serialize)]
pub struct TestModeBlocker {
    /// Machine-readable kind: "WorktreeDirty" | "MainDirty" | "Detached" |
    /// "AlreadyInTestMode" | "NotIsolated" | "NoBranch" | "NoProject".
    /// The UI maps this to the right modal / error toast.
    pub kind: String,
    /// Human-readable explanation, already localized? No — we keep English
    /// here for consistency with other API errors, UI translates via
    /// kind-based keys. This string is the fallback for unknown kinds.
    pub message: String,
    /// Optional per-kind details (dirty file list, current branch name…).
    /// Serialized as raw JSON so each kind can shape its own payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
}

/// POST /api/discussions/:id/test-mode/enter
pub async fn test_mode_enter(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<TestModeEnterRequest>,
) -> Json<ApiResponse<TestModeEnterResult>> {
    // Inline shortcut — preflight blockers travel inside `ApiResponse::ok`
    // because the request itself succeeded (we answered with a reason);
    // only infrastructure failures are errors. The UI matches on
    // `status: "blocked"` (tag) to show the right modal.
    let blocked = |kind: &str, message: String, details: Option<serde_json::Value>| {
        Json(ApiResponse::ok(TestModeEnterResult::Blocked(
            TestModeBlocker {
                kind: kind.into(),
                message,
                details,
            },
        )))
    };

    // KT-2209 — its worktree is removed then re-attached below: one at a time
    // per discussion, never beside a dispatch provisioning it.
    let _provisioning = crate::core::worktree::ProvisioningLock::acquire(&id).await;
    let did = id.clone();
    let disc = match state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &did))
        .await
    {
        Ok(Some(d)) => d,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionMissing,
                "Discussion not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionReadFailed,
                format!("DB error: {}", e),
            ))
        }
    };

    if disc.test_mode_restore_branch.is_some() {
        return blocked(
            "AlreadyInTestMode",
            "Already in test mode — call /test-mode/exit first".into(),
            None,
        );
    }

    let branch = match &disc.worktree_branch {
        Some(b) if !b.is_empty() => b.clone(),
        _ => {
            return blocked(
                "NoBranch",
                "Discussion has no worktree branch — switch to Isolated mode first".into(),
                None,
            )
        }
    };

    let pid = match &disc.project_id {
        Some(p) => p.clone(),
        None => return blocked("NoProject", "Discussion has no project".into(), None),
    };

    let project = match state
        .db
        .with_conn(move |conn| crate::db::projects::get_project(conn, &pid))
        .await
    {
        Ok(Some(p)) => p,
        _ => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::ProjectMissing,
                "Project not found",
            ))
        }
    };

    let repo_path = crate::core::scanner::resolve_host_path(&project.path);

    // ── Preflight #1: worktree must be clean ────────────────────────────
    if let Some(ref wp) = disc.workspace_path {
        let wt_resolved = crate::core::scanner::resolve_host_path(wp);
        let dirty =
            off_runtime(move || crate::core::worktree::worktree_dirty_files(&wt_resolved)).await;
        match dirty {
            Ok(files) if !files.is_empty() => {
                let count = files.len();
                return blocked(
                    "WorktreeDirty",
                    format!(
                        "Worktree has {} uncommitted file(s) — commit them first",
                        count
                    ),
                    Some(serde_json::json!({ "files": files })),
                );
            }
            Err(e) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscGitCheck,
                    format!("Failed to check worktree: {}", e),
                ))
            }
            _ => {}
        }
    }

    // ── Preflight #2 + #3: main repo state ──────────────────────────────
    let state_before = off_runtime({
        let repo = repo_path.clone();
        move || crate::core::worktree::main_repo_state(&repo)
    })
    .await;
    let state_before = match state_before {
        Ok(s) => s,
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitCheck,
                format!("Failed to check main repo: {}", e),
            ))
        }
    };

    if state_before.is_detached && !req.force {
        return blocked(
            "Detached",
            "Main repo is in detached HEAD state — pass force=true to proceed".into(),
            None,
        );
    }

    let mut stashed = false;
    let stash_message = format!("kronn:auto-{}", disc.id);
    if !state_before.dirty_files.is_empty() {
        if !req.stash_dirty {
            return blocked(
                "MainDirty",
                format!(
                    "Main repo has {} uncommitted file(s) on `{}` — commit, stash, or re-run with stash_dirty=true",
                    state_before.dirty_files.len(),
                    if state_before.current_branch.is_empty() { "detached" } else { &state_before.current_branch }
                ),
                Some(serde_json::json!({
                    "files": state_before.dirty_files,
                    "current_branch": state_before.current_branch,
                })),
            );
        }
        let pushed = off_runtime({
            let (repo, message) = (repo_path.clone(), stash_message.clone());
            move || crate::core::worktree::stash_push(&repo, &message)
        })
        .await;
        match pushed {
            Ok(true) => {
                stashed = true;
            }
            Ok(false) => {} // no-op, tree cleaned itself between checks
            Err(e) => {
                return Json(ApiResponse::err_coded(
                    ApiErrorCode::DiscGitStash,
                    format!("Failed to stash dirty files: {}", e),
                ))
            }
        }
    }

    // ── Unlock worktree (must happen BEFORE checkout, so the branch is
    //    free to be checked out in the main repo) ───────────────────────
    if let Some(ref wp) = disc.workspace_path {
        let removed = off_runtime({
            let (repo, wp, message) = (repo_path.clone(), wp.clone(), stash_message.clone());
            move || {
                let removed = crate::core::worktree::remove_discussion_worktree(&repo, &wp, None);
                if removed.is_err() && stashed {
                    let _ = crate::core::worktree::stash_pop_by_message(&repo, &message);
                }
                removed
            }
        })
        .await;
        if let Err(e) = removed {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitUnlock,
                format!("Failed to unlock worktree: {}", e),
            ));
        }
        let did = disc.id.clone();
        if let Err(e) = state
            .db
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE discussions SET workspace_path = NULL WHERE id = ?1",
                    rusqlite::params![did],
                )?;
                Ok(())
            })
            .await
        {
            // Worktree is already gone on disk — a stale pointer is
            // recoverable, but say so instead of pretending it's clean.
            tracing::warn!("Test mode: worktree removed but clearing workspace_path failed: {e}");
        }
    }

    // ── Checkout the discussion branch in the main repo ─────────────────
    let checked_out = off_runtime({
        let (repo, branch, message) = (repo_path.clone(), branch.clone(), stash_message.clone());
        let (name, title) = (
            project.name.clone(),
            crate::core::worktree::discussion_worktree_slug(
                &disc.title,
                disc.worktree_branch.as_deref(),
            ),
        );
        move || {
            let checked_out = crate::core::worktree::checkout_branch(&repo, &branch);
            if checked_out.is_err() {
                // Full rollback: re-create worktree + pop stash.
                let _ = crate::core::worktree::reattach_worktree(&repo, &name, &title, &branch);
                if stashed {
                    let _ = crate::core::worktree::stash_pop_by_message(&repo, &message);
                }
            }
            checked_out
        }
    })
    .await;
    if let Err(e) = checked_out {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitCheckout,
            format!("Checkout failed, rolled back: {}", e),
        ));
    }

    // ── Persist test-mode state in DB ────────────────────────────────────
    // This row is the ONLY record of how to undo the working-tree mutation we
    // just made (previous branch + the stash holding the user's dirty files).
    // If it doesn't persist, exiting test mode can't restore and the stash
    // pointer is lost — so a failure here rolls the checkout back instead of
    // reporting success.
    let previous_branch = state_before.current_branch.clone();
    let restore = previous_branch.clone();
    let stash_ref_clone = if stashed {
        Some(stash_message.clone())
    } else {
        None
    };
    let did = disc.id.clone();
    if let Err(e) = state
        .db
        .with_conn(move |conn| {
            crate::db::discussions::update_discussion_test_mode(
                conn,
                &did,
                Some(&restore),
                stash_ref_clone.as_deref(),
            )
        })
        .await
    {
        let _ = off_runtime({
            let (repo, previous, branch) =
                (repo_path.clone(), previous_branch.clone(), branch.clone());
            let (name, title, message) = (
                project.name.clone(),
                crate::core::worktree::discussion_worktree_slug(
                    &disc.title,
                    disc.worktree_branch.as_deref(),
                ),
                stash_message.clone(),
            );
            move || {
                let _ = crate::core::worktree::checkout_branch(&repo, &previous);
                let _ = crate::core::worktree::reattach_worktree(&repo, &name, &title, &branch);
                if stashed {
                    let _ = crate::core::worktree::stash_pop_by_message(&repo, &message);
                }
                Ok(())
            }
        })
        .await;
        let detail = format!(
            "Could not persist test-mode restore state ({e}) — checkout rolled back to `{previous_branch}`"
        );
        return Json(
            ApiResponse::err_coded(ApiErrorCode::DiscGitRestoreState, detail)
                .with_error_params([("branch".into(), previous_branch)].into()),
        );
    }

    tracing::info!(
        "Test mode ON for disc '{}': main repo {} → {} (stashed={})",
        disc.title,
        previous_branch,
        branch,
        stashed
    );

    Json(ApiResponse::ok(TestModeEnterResult::Ok(
        TestModeEnterResponse {
            previous_branch,
            tested_branch: branch,
            stashed,
            was_detached: state_before.is_detached,
        },
    )))
}

/// POST /api/discussions/:id/test-mode/exit
pub async fn test_mode_exit(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Json<ApiResponse<TestModeExitResponse>> {
    // KT-2209 — its worktree is re-attached below: one at a time per discussion.
    let _provisioning = crate::core::worktree::ProvisioningLock::acquire(&id).await;
    let did = id.clone();
    let disc = match state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &did))
        .await
    {
        Ok(Some(d)) => d,
        Ok(None) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionMissing,
                "Discussion not found",
            ))
        }
        Err(e) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscussionReadFailed,
                format!("DB error: {}", e),
            ))
        }
    };

    let restore_branch = match &disc.test_mode_restore_branch {
        Some(b) if !b.is_empty() => b.clone(),
        _ => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitTestInactive,
                "Not in test mode",
            ))
        }
    };
    let stash_ref = disc.test_mode_stash_ref.clone();

    let pid = match &disc.project_id {
        Some(p) => p.clone(),
        None => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitNoProject,
                "Discussion has no project",
            ))
        }
    };
    let project = match state
        .db
        .with_conn(move |conn| crate::db::projects::get_project(conn, &pid))
        .await
    {
        Ok(Some(p)) => p,
        _ => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::ProjectMissing,
                "Project not found",
            ))
        }
    };
    let repo_path = crate::core::scanner::resolve_host_path(&project.path);

    // Checkout the user's previous branch. If this fails we stop here —
    // the user needs to resolve whatever conflict is blocking it manually
    // (probably they committed to the branch during the test).
    let checked_out = off_runtime({
        let (repo, restore) = (repo_path.clone(), restore_branch.clone());
        move || crate::core::worktree::checkout_branch(&repo, &restore)
    })
    .await;
    if let Err(e) = checked_out {
        let detail = format!(
            "Failed to checkout back to `{}`: {}. Resolve manually, then call /test-mode/exit again.",
            restore_branch, e
        );
        return Json(
            ApiResponse::err_coded(ApiErrorCode::DiscGitRestore, detail)
                .with_error_params([("branch".into(), restore_branch)].into()),
        );
    }

    // Pop the stash if we had one. On conflict we warn but leave the
    // stash intact — the user can pop it manually once they've sorted it.
    let mut unstashed = false;
    let mut stash_warn: Option<String> = None;
    if let Some(ref msg) = stash_ref {
        let popped = off_runtime({
            let (repo, message) = (repo_path.clone(), msg.clone());
            move || crate::core::worktree::stash_pop_by_message(&repo, &message)
        })
        .await;
        match popped {
            Ok(()) => {
                unstashed = true;
            }
            Err(e) => {
                stash_warn = Some(e);
            }
        }
    }

    // Re-create the worktree so the discussion can keep working.
    let worktree_branch = disc.worktree_branch.clone().unwrap_or_default();
    let mut worktree_restored = false;
    if !worktree_branch.is_empty() {
        let reattached = off_runtime({
            let (repo, name, title) = (
                repo_path.clone(),
                project.name.clone(),
                crate::core::worktree::discussion_worktree_slug(
                    &disc.title,
                    disc.worktree_branch.as_deref(),
                ),
            );
            move || crate::core::worktree::reattach_worktree(&repo, &name, &title, &worktree_branch)
        })
        .await;
        match reattached {
            Ok(info) => {
                worktree_restored = true;
                let did = disc.id.clone();
                let wp = info.path.clone();
                let wb = info.branch.clone();
                let _ = state
                    .db
                    .with_conn(move |conn| {
                        crate::db::discussions::update_discussion_workspace(conn, &did, &wp, &wb)
                    })
                    .await;
            }
            Err(e) => {
                tracing::warn!("Failed to restore worktree for '{}': {}", disc.title, e);
            }
        }
    }

    // Clear test-mode tracking fields.
    let did = disc.id.clone();
    let _ = state
        .db
        .with_conn(move |conn| {
            crate::db::discussions::update_discussion_test_mode(conn, &did, None, None)
        })
        .await;

    tracing::info!(
        "Test mode OFF for disc '{}': restored `{}` (unstashed={}, worktree={})",
        disc.title,
        restore_branch,
        unstashed,
        worktree_restored
    );

    // Stash-pop failure is non-fatal here: we already cleared the
    // test_mode fields in DB and switched the working tree back to
    // `restore_branch`. Returning `Err` would make the UI think the
    // exit failed, when really the user is back on their branch and
    // just needs to recover the stash manually. Surface the issue as
    // a `warning` field on the success envelope instead.
    let warning = stash_warn.map(|w| {
        format!(
            "Stash pop failed: {}. Your work is safe — run `git stash list` to find it.",
            w
        )
    });

    Json(ApiResponse::ok(TestModeExitResponse {
        restored_branch: restore_branch,
        unstashed,
        worktree_restored,
        warning,
    }))
}

pub async fn disc_exec(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<DiscExecRequest>,
) -> Json<ApiResponse<ExecResponse>> {
    let cmd = req.command.trim().to_string();
    if cmd.is_empty() {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitCommandEmpty,
            "Empty command",
        ));
    }

    // Require full_access on at least one agent (only enforced when agents are installed)
    {
        let config = state.config.read().await;
        if config.agents.any_installed() && !config.agents.any_full_access() {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitAccess,
                "Terminal requires full_access enabled on at least one agent",
            ));
        }
    }

    // Validate command against strict allowlist
    if let Err(msg) = super::git_ops::validate_exec_command(&cmd) {
        return Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitCommandRefused,
            msg,
        ));
    }

    let (work_dir, _) =
        match resolve_discussion_work_dir(&state, &id, req.workspace_id.as_deref()).await {
            Ok(v) => v,
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::DiscGitWorkspace, e)),
        };

    // Rate-limit concurrent exec calls via the shared agent semaphore
    let _permit = match state.agent_semaphore.acquire().await {
        Ok(p) => p,
        Err(_) => {
            return Json(ApiResponse::err_coded(
                ApiErrorCode::DiscGitShutdown,
                "Server is shutting down",
            ))
        }
    };

    let github_env = discussion_github_env(&state, &id).await;
    let result =
        tokio::task::spawn_blocking(move || super::git_ops::run_exec(&work_dir, &cmd, &github_env))
            .await
            .unwrap_or_else(|e| Err(format!("Task failed: {}", e)));

    match result {
        Ok(resp) => Json(ApiResponse::ok(resp)),
        Err(e) => Json(ApiResponse::err_coded(
            ApiErrorCode::DiscGitCommandFailed,
            e,
        )),
    }
}

/// POST /api/discussions/:id/git-pr
pub async fn disc_create_pr(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(req): Json<DiscCreatePrRequest>,
) -> Json<ApiResponse<serde_json::Value>> {
    let (work_dir, _) =
        match resolve_discussion_work_dir(&state, &id, req.workspace_id.as_deref()).await {
            Ok(v) => v,
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::DiscGitWorkspace, e)),
        };

    let own_branch = match discussion_push_branch(&state, &id, req.workspace_id.as_deref()).await {
        Ok(v) => v,
        Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::DiscGitBranch, e)),
    };
    let title = req.title;
    let body = req.body;
    let base = req.base;
    let github_env = discussion_github_env(&state, &id).await;
    let result = tokio::task::spawn_blocking(move || {
        super::git_ops::run_create_pr(
            &work_dir,
            &title,
            &body,
            &base,
            &github_env,
            own_branch.as_deref(),
        )
    })
    .await
    .unwrap_or_else(|e| Err(format!("Task failed: {}", e)));

    match result {
        Ok(url) => Json(ApiResponse::ok(serde_json::json!({ "url": url }))),
        Err(e) => Json(ApiResponse::err_coded(ApiErrorCode::DiscGitPullRequest, e)),
    }
}

/// The PR template of the checkout `work_dir` and where it comes from: the project's own
/// file, or Kronn's default naming the current branch.
fn pr_template_of(work_dir: &std::path::Path) -> (String, &'static str) {
    if let Some(template) = super::git_ops::read_pr_template(work_dir) {
        return (template, "project");
    }
    (
        super::git_ops::default_pr_template(&super::git_ops::current_branch_name(work_dir)),
        "kronn",
    )
}

/// GET /api/discussions/:id/pr-template
pub async fn disc_pr_template(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(query): Query<DiscWorkspaceSelection>,
) -> Json<ApiResponse<serde_json::Value>> {
    let (work_dir, _) =
        match resolve_discussion_work_dir(&state, &id, query.workspace_id.as_deref()).await {
            Ok(v) => v,
            Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::DiscGitWorkspace, e)),
        };

    // The git and the read off the runtime, the git within its time bound (KT-2084).
    let (template, source) = match off_runtime(move || Ok(pr_template_of(&work_dir))).await {
        Ok(found) => found,
        Err(e) => return Json(ApiResponse::err_coded(ApiErrorCode::DiscGitTemplate, e)),
    };

    Json(ApiResponse::ok(serde_json::json!({
        "template": template,
        "source": source,
    })))
}

/// Build MCP context from global MCP configs for general discussions (no project).
/// Lists the server names so the agent knows which MCP tools are available.
async fn build_global_mcp_context(state: &AppState) -> Option<String> {
    let configs = state
        .db
        .with_conn(crate::db::mcps::list_configs)
        .await
        .ok()?;

    let global_configs: Vec<_> = configs.into_iter().filter(|c| c.include_general).collect();
    if global_configs.is_empty() {
        return None;
    }

    let servers = state
        .db
        .with_conn(crate::db::mcps::list_servers)
        .await
        .unwrap_or_default();
    let server_map: std::collections::HashMap<String, String> = servers
        .into_iter()
        .map(|s| (s.id.clone(), s.name.clone()))
        .collect();

    let mut result = String::from("## MCP Servers available\n\n");
    result.push_str("You have access to the following MCP servers (global). ");
    result.push_str(
        "Use their tools (prefixed `mcp__<server>__<tool>`) instead of Bash workarounds.\n\n",
    );
    result.push_str("Available servers:\n");
    for cfg in &global_configs {
        let name = server_map
            .get(&cfg.server_id)
            .cloned()
            .unwrap_or_else(|| cfg.label.clone());
        result.push_str(&format!("- **{}** ({})\n", cfg.label, name));
    }
    result.push('\n');
    let preference_plugins = state
        .db
        .with_conn(|conn| crate::core::mcp_scanner::collect_active_plugin_preferences(conn, None))
        .await
        .unwrap_or_default();
    result.push_str(
        &crate::core::mcp_scanner::build_plugin_invocation_preferences(&preference_plugins),
    );

    Some(result)
}

/// Build global MCP context AND write .mcp.json for general (no-project) discussions.
pub async fn prepare_general_mcp(
    state: &AppState,
    workspace_path: &Option<String>,
) -> Option<String> {
    let work_dir = workspace_path
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().to_string_lossy().to_string());
    {
        let db = state.db.clone();
        let cfg = state.config.read().await;
        if let Some(ref secret) = cfg.encryption_secret {
            let secret = secret.clone();
            let wd = work_dir;
            let _ = db
                .with_conn(move |conn| {
                    if let Err(e) =
                        crate::core::mcp_scanner::write_general_mcp_json(conn, &secret, &wd)
                    {
                        tracing::warn!(
                            "Plugins of the discussion without a project not written: {e}"
                        );
                    }
                    Ok(())
                })
                .await;
        }
    }
    build_global_mcp_context(state).await
}

#[cfg(all(test, feature = "full-tests"))]
mod tests {
    use super::*;
    use crate::core::config::default_config;
    use crate::db::Database;
    use crate::DEFAULT_MAX_CONCURRENT_AGENTS;
    use std::process::Command;
    use std::sync::Arc;
    use tokio::sync::RwLock;

    fn scoped_disc_commit_repo() -> tempfile::TempDir {
        let repo = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            let output = Command::new("git")
                .args(args)
                .current_dir(repo.path())
                .output()
                .unwrap();
            assert!(output.status.success(), "git {args:?} failed");
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.name", "Kronn Test"]);
        git(&["config", "user.email", "kronn@example.test"]);
        std::fs::write(repo.path().join("a.txt"), "base a\n").unwrap();
        std::fs::write(repo.path().join("b.txt"), "base b\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-m", "initial"]);
        std::fs::write(repo.path().join("a.txt"), "changed a\n").unwrap();
        std::fs::write(repo.path().join("b.txt"), "changed b\n").unwrap();
        git(&["add", "b.txt"]);
        repo
    }

    fn disc_git_names(repo: &std::path::Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(repo)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?} failed");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[tokio::test]
    async fn discussion_git_commit_validation_keeps_the_file_in_the_detail() {
        let state = AppState::new_defaults(
            Arc::new(RwLock::new(default_config())),
            Arc::new(Database::open_in_memory().expect("in-memory DB")),
            DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        for (files, message, code, detail) in [
            (vec![], "save", "disc_git_files", "No files"),
            (vec!["a".into()], "", "disc_git_message", "Commit message"),
            (vec!["../a".into()], "save", "disc_git_path", "../a"),
        ] {
            let request = DiscGitCommitRequest {
                files,
                message: message.into(),
                sign: false,
                amend: false,
                workspace_id: None,
            };
            let Json(response) =
                disc_git_commit(State(state.clone()), Path("room".into()), Json(request)).await;
            assert_eq!(response.error_code.as_deref(), Some(code));
            assert!(response
                .error
                .as_deref()
                .is_some_and(|s| s.contains(detail)));
        }
    }

    #[tokio::test]
    async fn discussion_commit_endpoint_commits_only_requested_paths() {
        let repo = scoped_disc_commit_repo();
        let state = AppState::new_defaults(
            Arc::new(RwLock::new(default_config())),
            Arc::new(Database::open_in_memory().expect("in-memory DB")),
            DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let path = repo.path().to_string_lossy().to_string();
        state
            .db
            .with_conn(move |connection| {
                connection.execute(
                    "INSERT INTO projects
                     (id, name, path, ai_config_json, created_at, updated_at)
                     VALUES ('project-disc-commit', 'Project', ?1, '{}', 'now', 'now')",
                    [&path],
                )?;
                connection.execute(
                    "INSERT INTO discussions
                     (id, project_id, title, agent, language, created_at, updated_at)
                     VALUES ('disc-scoped-commit', 'project-disc-commit', 'Disc',
                             'Codex', 'en', 'now', 'now')",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let response = disc_git_commit(
            State(state),
            Path("disc-scoped-commit".into()),
            Json(DiscGitCommitRequest {
                files: vec!["a.txt".into()],
                message: "test: scoped discussion commit".into(),
                amend: false,
                sign: false,
                workspace_id: None,
            }),
        )
        .await
        .0;
        assert!(response.success, "discussion commit endpoint must succeed");
        assert_eq!(
            disc_git_names(repo.path(), &["diff", "HEAD^", "HEAD", "--name-only"]),
            "a.txt"
        );
        assert_eq!(
            disc_git_names(repo.path(), &["diff", "--cached", "--name-only"]),
            "b.txt",
            "an unrelated staged file must remain staged"
        );
    }

    #[tokio::test]
    async fn detached_child_workspace_keeps_commits_files_and_diff_visible_from_parent() {
        let repo = scoped_disc_commit_repo();
        // Start from a clean base, then create the exact one-commit range whose
        // checkout will be considered physically cleaned.
        Command::new("git")
            .args(["reset", "--hard", "HEAD"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        let base = disc_git_names(repo.path(), &["rev-parse", "HEAD"]);
        std::fs::write(repo.path().join("agent.txt"), "durable evidence\n").unwrap();
        Command::new("git")
            .args(["add", "agent.txt"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        Command::new("git")
            .args(["commit", "-m", "agent: durable change"])
            .current_dir(repo.path())
            .output()
            .unwrap();
        let head = disc_git_names(repo.path(), &["rev-parse", "HEAD"]);

        let state = AppState::new_defaults(
            Arc::new(RwLock::new(default_config())),
            Arc::new(Database::open_in_memory().expect("in-memory DB")),
            DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        let path = repo.path().to_string_lossy().to_string();
        let base_db = base.clone();
        let head_db = head.clone();
        state
            .db
            .with_conn(move |connection| {
                connection.execute(
                    "INSERT INTO projects
                     (id, name, path, ai_config_json, created_at, updated_at)
                     VALUES ('p-code-history', 'Project', ?1, '{}', 'now', 'now')",
                    [&path],
                )?;
                for (id, title) in [("d-parent-code", "Parent"), ("d-child-code", "Child")] {
                    connection.execute(
                        "INSERT INTO discussions
                         (id, project_id, title, agent, language, created_at, updated_at)
                         VALUES (?1, 'p-code-history', ?2, 'Codex', 'en', 'now', 'now')",
                        rusqlite::params![id, title],
                    )?;
                }
                connection.execute(
                    "INSERT INTO discussion_workspaces
                     (id, disc_id, project_id, workspace_path, canonical_path,
                      branch, head_sha, ownership, state, created_at, updated_at,
                      parent_discussion_id, base_sha)
                     VALUES ('ws-cleaned', 'd-child-code', 'p-code-history', '/gone/worktree', NULL,
                             'kronn/task/KT-451-test', ?1, 'managed', 'detached', 'now', 'now',
                             'd-parent-code', ?2)",
                    rusqlite::params![head_db, base_db],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let response = disc_git_status(
            State(state.clone()),
            Path("d-parent-code".into()),
            Query(DiscWorkspaceSelection {
                workspace_id: Some("ws-cleaned".into()),
                ..DiscWorkspaceSelection::default()
            }),
        )
        .await
        .0;
        assert!(response.success, "historical status must succeed");
        let status = response.data.expect("status payload");
        assert_eq!(status.workspace.as_ref().unwrap().state, "detached");
        assert_eq!(
            status.workspace.as_ref().unwrap().head_sha.as_deref(),
            Some(head.as_str())
        );
        assert_eq!(status.commits.len(), 1);
        assert_eq!(status.commits[0].subject, "agent: durable change");
        assert_eq!(status.committed_files.len(), 1);
        assert_eq!(status.committed_files[0].path, "agent.txt");

        let diff = disc_git_diff(
            State(state),
            Path("d-parent-code".into()),
            Query(DiscGitDiffQuery {
                path: "agent.txt".into(),
                committed: Some(true),
                workspace_id: Some("ws-cleaned".into()),
            }),
        )
        .await
        .0;
        assert!(diff.success, "historical diff must succeed");
        assert!(diff.data.unwrap().diff.contains("durable evidence"));
    }

    /// KT-2084 — no route of this file runs git or reads a checkout on a thread of the async
    /// runtime: each such call sits inside `off_runtime` or `spawn_blocking`.
    #[test]
    fn every_git_of_these_routes_runs_off_the_runtime() {
        let on_runtime = calls_on_runtime(
            "api/disc_git.rs",
            &["crate::core::worktree::", "super::git_ops::"],
            None,
        );
        assert!(
            on_runtime.is_empty(),
            "on the async runtime: {on_runtime:#?}"
        );
    }

    /// KT-2100 — the build-artifact cleanup of the maintenance and disk routes walks a whole
    /// tree: it never runs on a thread of the async runtime.
    #[test]
    fn the_build_artifact_cleanup_runs_off_the_runtime() {
        for file in ["api/maintenance.rs", "api/disk.rs"] {
            let on_runtime = calls_on_runtime(
                file,
                &["worktree::"],
                Some(&["clean_worktree_build_artifacts"]),
            );
            assert!(
                on_runtime.is_empty(),
                "{file}, on the async runtime: {on_runtime:#?}"
            );
        }
    }

    /// The calls into `modules` (only the names in `only`, when given) of the production part
    /// of `relative` made in an `async fn` outside `off_runtime` / `spawn_blocking`.
    fn calls_on_runtime(relative: &str, modules: &[&str], only: Option<&[&str]>) -> Vec<String> {
        let path = std::path::Path::new(crate::BACKEND_DIR)
            .join("src")
            .join(relative);
        let text = std::fs::read_to_string(path).unwrap();
        let lines: Vec<&str> = text
            .lines()
            .take_while(|line| !line.starts_with("mod tests"))
            .collect();
        let indent = |line: &str| line.len() - line.trim_start().len();
        let leaves = |line: &str| line.contains("off_runtime(") || line.contains("spawn_blocking(");
        // Neither runs git nor reads a file.
        let pure = [
            "validate_exec_command",
            "default_pr_template",
            "is_worktree_path",
        ];
        let mut on_runtime = Vec::new();
        for (at, line) in lines.iter().enumerate() {
            // A name asked for by itself is found unqualified too (an imported function).
            let bare = only.into_iter().flatten().find_map(|name| {
                let at = line.find(&format!("{name}("))?;
                let before = line[..at].chars().next_back();
                (!before.is_some_and(|c| c.is_alphanumeric() || c == '_')).then(|| &line[at..])
            });
            let called = modules
                .iter()
                .find_map(|module| line.split_once(module).map(|(_, rest)| rest))
                .or(bare);
            let Some(called) = called else { continue };
            let name: String = called
                .chars()
                .take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '_')
                .collect();
            let is_call = called[name.len()..].starts_with('(');
            let skipped = pure.contains(&name.as_str())
                || only.is_some_and(|only| !only.contains(&name.as_str()));
            if !is_call || line.trim_start().starts_with("//") || skipped {
                continue;
            }
            // What the call is nested in, read from rustfmt's indentation, up to its function.
            let (mut depth, mut off, mut function) = (indent(line), leaves(line), "");
            for outer in lines[..at].iter().rev() {
                if outer.trim().is_empty() {
                    continue;
                }
                if indent(outer) < depth {
                    depth = indent(outer);
                    off |= leaves(outer);
                }
                if depth == 0 && !outer.starts_with("//") && outer.contains("fn ") {
                    function = outer;
                    break;
                }
            }
            if !off && function.contains("async fn ") {
                on_runtime.push(format!("{}: {}", at + 1, line.trim()));
            }
        }
        on_runtime
    }

    /// KT-2100 — a discussion's own lane declared again as an external workspace (its row's
    /// branch read from a `HEAD` the agent moved to `main`), through any spelling of its path,
    /// pushes only the lane's branch; the owner's main checkout and a worktree Kronn did not
    /// make push what their `HEAD` names.
    #[tokio::test]
    async fn a_declared_row_on_a_lane_pushes_only_the_branch_kronn_recorded() {
        let root = tempfile::tempdir().unwrap();
        let main = root.path().canonicalize().unwrap().join("p");
        let lane = main.join(".kronn/worktrees/p--d");
        let manual = main.join(".kronn/worktrees/mine");
        for dir in [&lane, &manual] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let link = root.path().join("lane-link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&lane, &link).unwrap();
        let text = |path: &std::path::Path| path.to_string_lossy().to_string();
        let (main_s, lane_s, manual_s, link_s) =
            (text(&main), text(&lane), text(&manual), text(&link));
        let state = AppState::new_defaults(
            Arc::new(RwLock::new(default_config())),
            Arc::new(Database::open_in_memory().expect("in-memory DB")),
            DEFAULT_MAX_CONCURRENT_AGENTS,
        );
        state
            .db
            .with_conn(move |connection| {
                connection.execute(
                    "INSERT INTO projects (id, name, path, ai_config_json, created_at, updated_at)
                     VALUES ('p', 'Project', ?1, '{}', 'now', 'now')",
                    [&main_s],
                )?;
                for (id, mode, path, branch) in [
                    ("d", "Isolated", lane_s.as_str(), Some("kronn/d")),
                    ("direct", "Direct", main_s.as_str(), None),
                ] {
                    connection.execute(
                        "INSERT INTO discussions (id, project_id, title, agent, language,
                          created_at, updated_at, workspace_mode, workspace_path, worktree_branch)
                         VALUES (?1, 'p', 'D', 'Codex', 'en', 'now', 'now', ?2, ?3, ?4)",
                        rusqlite::params![id, mode, path, branch],
                    )?;
                }
                for (id, path) in [
                    ("on-lane", lane_s.as_str()),
                    ("through-link", link_s.as_str()),
                    ("manual", manual_s.as_str()),
                    ("main", main_s.as_str()),
                ] {
                    connection.execute(
                        "INSERT INTO discussion_workspaces
                         (id, disc_id, project_id, workspace_path, canonical_path, branch,
                          ownership, state, created_at, updated_at)
                         VALUES (?1, 'd', 'p', ?2, ?2, 'main', 'external', 'attached',
                                 'now', 'now')",
                        rusqlite::params![id, path],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();

        let branch = |id: &'static str| discussion_push_branch(&state, "d", Some(id));
        let recorded = Ok(Some("kronn/d".to_string()));
        assert_eq!(branch("on-lane").await, recorded);
        #[cfg(unix)]
        assert_eq!(branch("through-link").await, recorded);
        assert_eq!(branch("manual").await, Ok(None));
        assert_eq!(branch("main").await, Ok(None));
        // The Direct discussion pushes from the owner's checkout as before.
        assert_eq!(
            discussion_push_branch(&state, "direct", None).await,
            Ok(None)
        );
    }

    /// KT-2100 — which branch a discussion's push may carry, from Kronn's records only.
    #[test]
    fn a_worktree_push_may_carry_only_the_branch_kronn_recorded() {
        let record = |branch: Option<&str>, kronn_made| CheckoutRecord {
            branch: branch.map(str::to_string),
            kronn_made,
        };
        let lane_path = "/p/.kronn/worktrees/proj--lane";
        let primary = |review, path: Option<&str>, branch: Option<&str>| PushBranchRule::Primary {
            review,
            workspace_path: path.map(str::to_string),
            branch: branch.map(str::to_string),
            checkout: record(
                None,
                path.is_some_and(|path| path.contains(".kronn/worktrees")),
            ),
        };
        let lane = Some(lane_path);
        assert_eq!(
            primary(false, lane, Some("kronn/lane")).own_branch(),
            Ok(Some("kronn/lane".to_string()))
        );
        assert!(primary(true, lane, None).own_branch().is_err());
        assert!(primary(false, lane, Some("")).own_branch().is_err());
        assert_eq!(primary(false, None, None).own_branch(), Ok(None));
        assert_eq!(primary(false, Some("/p"), None).own_branch(), Ok(None));
        let workspace = |managed, branch: &str, checkout| PushBranchRule::Workspace {
            managed,
            branch: branch.to_string(),
            checkout,
        };
        assert_eq!(
            workspace(true, "kronn/w", record(None, true)).own_branch(),
            Ok(Some("kronn/w".to_string()))
        );
        assert!(workspace(true, "", record(None, true))
            .own_branch()
            .is_err());
        assert_eq!(
            workspace(false, "anything", record(None, false)).own_branch(),
            Ok(None)
        );
        // A declared row on a Kronn checkout: the recorded branch, never the row's.
        assert_eq!(
            workspace(false, "main", record(Some("kronn/d"), true)).own_branch(),
            Ok(Some("kronn/d".to_string()))
        );
        assert!(workspace(false, "main", record(None, true))
            .own_branch()
            .is_err());
    }
}
