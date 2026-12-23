// KT-2209 — an Isolated discussion never runs in the project's main checkout.
//
// Batch children were inserted `Isolated` with no worktree, and the dispatch
// only re-attached a worktree whose branch was already recorded: children that
// wrote code in parallel all shared the main checkout. A single discussion
// whose worktree could not be made was kept and ran there too.
use super::crud::create;
use crate::models::*;
use crate::AppState;
use axum::extract::State;
use axum::response::IntoResponse;
use axum::Json;
use std::sync::Arc;
use tokio::sync::RwLock;

fn run_git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = crate::core::cmd::git_cmd()
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A repository whose default branch `main` has one commit, while the owner's
/// checkout is on `feature`, one commit ahead, with a file not committed.
/// Returns (repo, main's commit, feature's commit).
fn owner_checkout() -> (tempfile::TempDir, String, String) {
    let repo = tempfile::tempdir().unwrap();
    run_git(repo.path(), &["init", "-q", "-b", "main"]);
    std::fs::write(repo.path().join("a.txt"), "one").unwrap();
    run_git(repo.path(), &["add", "a.txt"]);
    run_git(repo.path(), &["commit", "-q", "-m", "one"]);
    let main = run_git(repo.path(), &["rev-parse", "HEAD"]);
    run_git(repo.path(), &["checkout", "-q", "-b", "feature"]);
    std::fs::write(repo.path().join("a.txt"), "two").unwrap();
    run_git(repo.path(), &["commit", "-q", "-am", "two"]);
    let feature = run_git(repo.path(), &["rev-parse", "HEAD"]);
    std::fs::write(repo.path().join("wip.txt"), "uncommitted").unwrap();
    (repo, main, feature)
}

async fn state_with_project(folder: &std::path::Path) -> AppState {
    let db = Arc::new(crate::db::Database::open_in_memory().expect("in-memory DB"));
    let path = folder.to_string_lossy().into_owned();
    db.with_conn(move |conn| {
        conn.execute(
            "INSERT INTO projects (id, name, path, ai_config_json, created_at, updated_at)
             VALUES ('p-iso', 'Isolated project', ?1, '{}', 'now', 'now')",
            [&path],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let config = Arc::new(RwLock::new(crate::core::config::default_config()));
    let state = AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS);
    // A discussion on an agent that cannot start is refused (KT-2323).
    state.declare_installed(&[AgentType::ClaudeCode]);
    state
}

fn quick_prompt() -> QuickPrompt {
    serde_json::from_value(serde_json::json!({
        "id": "qp-iso", "name": "Write code", "icon": "Q", "description": "Writes code",
        "prompt_template": "Change a.txt", "project_id": "p-iso", "variables": [],
        "agent": "ClaudeCode",
        "created_at": "2026-12-02T00:00:00Z", "updated_at": "2026-12-02T00:00:00Z"
    }))
    .unwrap()
}

/// An Isolated batch of `titles`, created like the HTTP batch route, the
/// `BatchQuickPrompt` step and the MCP tools create theirs.
async fn isolated_batch(state: &AppState, titles: &[&str], base: Option<&str>) -> Vec<String> {
    let titles: Vec<String> = titles.iter().map(|t| t.to_string()).collect();
    let base = base.map(str::to_owned);
    state
        .db
        .with_conn(move |conn| {
            let qp = quick_prompt();
            // A second batch in the same state reuses the Quick Prompt.
            let known: bool = conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM quick_prompts WHERE id = ?1)",
                [&qp.id],
                |row| row.get(0),
            )?;
            if !known {
                crate::db::quick_prompts::insert_quick_prompt(conn, &qp)?;
            }
            let created = crate::db::batch_launch::create_batch_run(
                conn,
                crate::db::batch_launch::CreateBatchRunInput {
                    quick_prompt: &qp,
                    items: titles
                        .iter()
                        .map(|title| crate::db::batch_launch::BatchItemInput {
                            title: title.clone(),
                            prompt: "Change a.txt".into(),
                            agent_override: None,
                        })
                        .collect(),
                    batch_name: Some("Isolated batch".into()),
                    project_id: None,
                    parent_run_id: None,
                    author_pseudo: None,
                    author_avatar_email: None,
                    language: "en".into(),
                    workspace_mode: "Isolated".into(),
                    base_branch: base,
                    chain_prompt_ids: Vec::new(),
                    chain_batch_items: Vec::new(),
                    group_concurrency_limit: None,
                },
            )?;
            Ok(created.discussion_ids)
        })
        .await
        .unwrap()
}

/// Dispatch the discussion's agent the way every route does, to the end of
/// its stream. The test agent is refused at spawn (native access is off in
/// tests): what matters is the working directory the dispatch prepared.
async fn dispatch(state: &AppState, id: &str) -> String {
    let sse = super::streaming::make_agent_stream(state.clone(), id.to_string(), None).await;
    let bytes = axum::body::to_bytes(sse.into_response().into_body(), usize::MAX)
        .await
        .expect("collect SSE body");
    String::from_utf8_lossy(&bytes).to_string()
}

async fn stored(state: &AppState, id: &str) -> Discussion {
    let id = id.to_string();
    state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &id))
        .await
        .unwrap()
        .expect("discussion stored")
}

fn same_dir(left: &str, right: &std::path::Path) -> bool {
    std::path::Path::new(left).canonicalize().ok() == right.canonicalize().ok()
}

async fn discussion_count(state: &AppState) -> i64 {
    state
        .db
        .with_conn(|conn| {
            Ok(
                conn.query_row("SELECT COUNT(*) FROM discussions", [], |row| {
                    row.get::<_, i64>(0)
                })?,
            )
        })
        .await
        .unwrap()
}

fn assert_main_checkout_untouched(repo: &std::path::Path, feature: &str) {
    assert_eq!(run_git(repo, &["rev-parse", "HEAD"]), feature);
    assert_eq!(
        run_git(repo, &["symbolic-ref", "HEAD"]),
        "refs/heads/feature"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("wip.txt")).unwrap(),
        "uncommitted"
    );
}

#[tokio::test]
async fn each_isolated_batch_child_gets_its_own_worktree_before_its_agent_runs() {
    let (repo, main, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    // The same title twice: a branch named after the title alone would hand
    // the second child the first one's checkout.
    let children = isolated_batch(&state, &["Fix the parser", "Fix the parser"], None).await;
    assert_eq!(children.len(), 2);

    let mut seen = Vec::new();
    for child in &children {
        dispatch(&state, child).await;
        let disc = stored(&state, child).await;
        assert_eq!(disc.workspace_mode, "Isolated");
        let workspace = disc
            .workspace_path
            .clone()
            .expect("the child has a worktree once its agent is dispatched");
        let branch = disc.worktree_branch.clone().expect("and a branch");
        assert!(
            !same_dir(&workspace, repo.path()),
            "the agent's work dir must not be the project folder: {workspace}"
        );
        assert!(
            crate::core::worktree::is_worktree_path(std::path::Path::new(&workspace)),
            "{workspace}"
        );
        let checkout = std::path::Path::new(&workspace);
        assert_eq!(
            run_git(checkout, &["rev-parse", "--abbrev-ref", "HEAD"]),
            branch.as_str(),
            "the worktree is on the child's own branch"
        );
        assert_eq!(
            run_git(checkout, &["rev-parse", "HEAD"]),
            main,
            "from the project's default branch, not the branch the owner has checked out"
        );
        assert!(!checkout.join("wip.txt").exists());
        seen.push((workspace, branch));
    }
    assert_ne!(seen[0].0, seen[1].0, "each child has its own worktree");
    assert_ne!(seen[0].1, seen[1].1, "and its own branch");

    // A second dispatch keeps the child in the same worktree.
    dispatch(&state, &children[0]).await;
    let again = stored(&state, &children[0]).await;
    assert_eq!(again.workspace_path.as_deref(), Some(seen[0].0.as_str()));
    assert_eq!(again.worktree_branch.as_deref(), Some(seen[0].1.as_str()));

    assert_main_checkout_untouched(repo.path(), &feature);
}

#[tokio::test]
async fn an_isolated_batch_starts_its_worktrees_from_the_requested_base_branch() {
    let (repo, _main, feature) = owner_checkout();
    // The owner moves off `feature` so a worktree may start from it.
    run_git(repo.path(), &["checkout", "-q", "main"]);
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["From feature"], Some("feature")).await;

    dispatch(&state, &children[0]).await;
    let disc = stored(&state, &children[0]).await;
    let workspace = disc.workspace_path.expect("a worktree");
    assert_eq!(
        run_git(std::path::Path::new(&workspace), &["rev-parse", "HEAD"]),
        feature
    );
}

#[tokio::test]
async fn an_isolated_batch_child_whose_worktree_cannot_be_made_does_not_run() {
    // The project folder is no git repository: no worktree can be made of it.
    let folder = tempfile::tempdir().unwrap();
    let state = state_with_project(folder.path()).await;
    let children = isolated_batch(&state, &["No repository"], None).await;

    let body = dispatch(&state, &children[0]).await;
    assert!(body.contains("event: error"), "the run is refused: {body}");
    assert!(body.contains("main checkout"), "{body}");

    let disc = stored(&state, &children[0]).await;
    assert_eq!(disc.workspace_path, None);
    assert_eq!(disc.worktree_branch, None);
    let error = disc
        .messages
        .iter()
        .find(|message| message.role == MessageRole::System)
        .expect("the person sees the error in the discussion");
    assert!(
        error
            .content
            .contains("Unable to create this discussion's worktree")
            && error.content.contains("main checkout"),
        "{}",
        error.content
    );
    assert!(
        !disc
            .messages
            .iter()
            .any(|message| message.role == MessageRole::Agent),
        "no agent ran"
    );
}

fn isolated_request(title: &str, base_branch: Option<&str>) -> CreateDiscussionRequest {
    serde_json::from_value(serde_json::json!({
        "project_id": "p-iso",
        "title": title,
        "agent": "ClaudeCode",
        "language": "en",
        "initial_prompt": "Change a.txt",
        "workspace_mode": "Isolated",
        "base_branch": base_branch,
    }))
    .expect("valid create payload")
}

#[tokio::test]
async fn an_isolated_discussion_whose_worktree_cannot_be_made_is_refused_not_kept() {
    let folder = tempfile::tempdir().unwrap();
    let state = state_with_project(folder.path()).await;

    let response = create(
        State(state.clone()),
        Json(isolated_request("No repository", None)),
    )
    .await;

    assert!(!response.0.success, "the creation must fail");
    let error = response.0.error.unwrap_or_default();
    assert!(
        error.contains("worktree") && error.contains("main checkout"),
        "the person sees why: {error}"
    );
    assert_eq!(discussion_count(&state).await, 0, "nothing was stored");
}

#[tokio::test]
async fn an_isolated_discussion_with_an_unknown_base_branch_is_refused() {
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;

    for base in ["no-such-branch", "--detach"] {
        let response = create(
            State(state.clone()),
            Json(isolated_request("Unknown base", Some(base))),
        )
        .await;
        assert!(!response.0.success, "{base} must be refused");
    }
    assert_eq!(discussion_count(&state).await, 0);
    assert_main_checkout_untouched(repo.path(), &feature);
}

#[tokio::test]
async fn an_isolated_discussion_is_created_with_its_worktree_from_the_default_branch() {
    let (repo, main, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;

    let discussion = create(
        State(state.clone()),
        Json(isolated_request("Single isolated", None)),
    )
    .await
    .0
    .data
    .expect("created");

    assert_eq!(discussion.workspace_mode, "Isolated");
    let workspace = discussion.workspace_path.clone().expect("a worktree");
    assert!(!same_dir(&workspace, repo.path()));
    assert!(discussion.worktree_branch.is_some());
    assert_eq!(
        run_git(std::path::Path::new(&workspace), &["rev-parse", "HEAD"]),
        main
    );
    // What was stored is what the dispatch reads its working directory from.
    let disc = stored(&state, &discussion.id).await;
    assert_eq!(disc.workspace_path.as_deref(), Some(workspace.as_str()));
    assert_eq!(disc.worktree_branch, discussion.worktree_branch);
    assert_main_checkout_untouched(repo.path(), &feature);
}

#[test]
fn a_dispatch_worktree_slug_keeps_the_discussion_id_when_the_title_is_long() {
    let long = "a very long title ".repeat(10);
    let slug = crate::core::worktree::dispatch_worktree_slug(&long, "1a2b3c4d-5e6f");
    assert!(slug.ends_with("-1a2b3c4d"), "{slug}");
    assert!(slug.chars().count() <= 60, "{slug}");
    assert_eq!(
        crate::core::worktree::dispatch_worktree_slug("", "1a2b3c4d-5e6f"),
        "1a2b3c4d"
    );
    assert_ne!(
        crate::core::worktree::dispatch_worktree_slug("Same", "11111111-x"),
        crate::core::worktree::dispatch_worktree_slug("Same", "22222222-x")
    );
}

#[tokio::test]
async fn isolated_discussions_of_one_title_get_their_own_worktrees_and_branches() {
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let mut seen = Vec::new();
    // A title with no letter used to give the branch `kronn/`, which git refuses.
    for title in ["Same title", "Same title", "!!!"] {
        let response = create(State(state.clone()), Json(isolated_request(title, None))).await;
        let discussion = response
            .0
            .data
            .unwrap_or_else(|| panic!("{title}: {:?}", response.0.error));
        let branch = discussion.worktree_branch.clone().expect("a branch");
        assert_ne!(branch, "kronn/", "{title}");
        assert!(branch.ends_with(&discussion.id[..8]), "{branch}");
        seen.push((discussion.workspace_path.expect("a worktree"), branch));
    }
    assert_ne!(seen[0].0, seen[1].0, "each discussion has its own worktree");
    assert_ne!(seen[0].1, seen[1].1, "and its own branch");
    assert_main_checkout_untouched(repo.path(), &feature);
}

#[tokio::test]
async fn an_isolated_discussion_without_a_base_starts_from_master_on_a_master_repository() {
    // The form no longer sends `main`: a repository whose default branch is
    // `master` gets its worktree from it.
    let repo = tempfile::tempdir().unwrap();
    run_git(repo.path(), &["init", "-q", "-b", "master"]);
    std::fs::write(repo.path().join("a.txt"), "one").unwrap();
    run_git(repo.path(), &["add", "a.txt"]);
    run_git(repo.path(), &["commit", "-q", "-m", "one"]);
    let master = run_git(repo.path(), &["rev-parse", "HEAD"]);
    run_git(repo.path(), &["checkout", "-q", "-b", "work"]);
    let state = state_with_project(repo.path()).await;

    let response = create(
        State(state.clone()),
        Json(isolated_request("On master", None)),
    )
    .await;
    let discussion = response
        .0
        .data
        .unwrap_or_else(|| panic!("{:?}", response.0.error));
    let workspace = discussion.workspace_path.expect("a worktree");
    assert_eq!(
        run_git(std::path::Path::new(&workspace), &["rev-parse", "HEAD"]),
        master
    );
}

#[tokio::test]
async fn re_locking_same_title_children_gives_each_its_own_worktree_back() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Fix the parser", "Fix the parser"], None).await;
    let mut own = Vec::new();
    for child in &children {
        dispatch(&state, child).await;
        let disc = stored(&state, child).await;
        own.push((
            disc.workspace_path.expect("a worktree"),
            disc.worktree_branch.expect("a branch"),
        ));
    }
    // Unlock both (the branch stays), then lock them again in turn: with the
    // folder named after the title, the second child got the first one's.
    for child in &children {
        let unlocked = crate::api::disc_git::worktree_unlock(
            State(state.clone()),
            axum::extract::Path(child.clone()),
        )
        .await;
        assert!(unlocked.0.success, "{:?}", unlocked.0.error);
    }
    for (child, (path, branch)) in children.iter().zip(&own) {
        let locked = crate::api::disc_git::worktree_lock(
            State(state.clone()),
            axum::extract::Path(child.clone()),
        )
        .await;
        assert!(locked.0.success, "{:?}", locked.0.error);
        let disc = stored(&state, child).await;
        let workspace = disc.workspace_path.expect("locked again");
        assert!(
            same_dir(&workspace, std::path::Path::new(path)),
            "{workspace} vs {path}"
        );
        assert_eq!(
            run_git(
                std::path::Path::new(&workspace),
                &["rev-parse", "--abbrev-ref", "HEAD"]
            ),
            branch.as_str(),
            "the worktree is on this child's own branch"
        );
    }
}

fn branch_exists(repo: &std::path::Path, branch: &str) -> bool {
    crate::core::cmd::git_cmd()
        .args(["rev-parse", "--verify", "--quiet"])
        .arg(format!("refs/heads/{branch}"))
        .current_dir(repo)
        .output()
        .expect("git runs")
        .status
        .success()
}

/// KT-2270 — a batch delete refused with `code`, naming `child` (and no path)
/// in the values its localized sentence shows.
fn assert_refused_as(
    refused: &ApiResponse<crate::api::workflows::DeletedBatchResponse>,
    code: &str,
    child: Option<&str>,
) {
    assert_eq!(
        refused.error_code.as_deref(),
        Some(code),
        "{:?}",
        refused.error
    );
    assert_eq!(
        refused.error_params.get("child").map(String::as_str),
        child,
        "{:?}",
        refused.error_params
    );
    assert!(
        refused
            .error_params
            .values()
            .all(|value| !value.contains('/')),
        "{:?}",
        refused.error_params
    );
}

async fn delete_batch(
    state: &AppState,
    run_id: &str,
) -> crate::models::ApiResponse<crate::api::workflows::DeletedBatchResponse> {
    super::crud::delete_batch_run_and_worktrees(
        State(state.clone()),
        axum::extract::Path(run_id.to_string()),
    )
    .await
    .0
}

/// KT-2270 — a finished execution that took a checkout once the releases ran
/// leaves nothing to cancel: the transaction refuses it as a held checkout.
#[tokio::test]
async fn a_batch_child_whose_finished_execution_holds_a_checkout_only_refuses_as_held() {
    use futures::FutureExt;
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Holder child"], None).await;
    let run_id = stored(&state, &children[0])
        .await
        .workflow_run_id
        .expect("a batch run");
    let task = state
        .db
        .with_conn(|conn| {
            let actor = PlanningActor {
                kind: PlanningActorKind::Backend,
                id: Some("test".into()),
                session_id: None,
                source_message_id: None,
                token_declared: false,
            };
            Ok(crate::db::planning::create_task(
                conn,
                &CreatePlanningTaskRequest {
                    title: "Hold a checkout".into(),
                    discussion_id: None,
                    idempotency_key: None,
                    description: "A task.".into(),
                    status: PlanningTaskStatus::Todo,
                    priority: Default::default(),
                    parent_id: None,
                    project_ids: vec!["p-iso".into()],
                    tags: vec![],
                    definition_of_done: vec![CreatePlanningDodItem {
                        id: None,
                        sentence: "The checkout is held.".into(),
                        completed: false,
                        verification: None,
                    }],
                    links: vec![],
                    actor,
                },
            )?
            .summary
            .reference)
        })
        .await
        .unwrap();
    let launched = Arc::new(std::sync::Mutex::new(None));
    let (db, child, slot) = (state.db.clone(), children[0].clone(), launched.clone());
    in_batch_delete(
        &run_id,
        super::crud::BatchDeletePhase::BeforeTransaction,
        move || {
            async move {
                let execution = crate::api::orchestration::provision_single_task_execution(
                    &db,
                    crate::api::orchestration::ProvisionInput {
                        task_reference: task,
                        parent_discussion_id: child,
                        worker: MessageTarget::agent(AgentType::ClaudeCode),
                        base_rev: Some("main".into()),
                        idempotency_key: Some("kt-2270-holder".into()),
                    },
                )
                .await
                .unwrap();
                let id = execution.id.clone();
                db.with_conn(move |conn| {
                    conn.execute(
                        "UPDATE task_executions SET status = 'Cancelled', finished_at = ?2 WHERE id = ?1",
                        rusqlite::params![id, "2020-01-01T00:00:00+00:00"],
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
                *slot.lock().unwrap() = Some(execution.id);
            }
            .boxed()
        },
    );

    let refused = delete_batch(&state, &run_id).await;

    assert!(!refused.success, "the delete must be refused");
    assert_eq!(
        refused.error_code.as_deref(),
        Some("batch_child_checkout_held"),
        "{:?}",
        refused.error
    );
    assert_eq!(refused.error_params.get("executions"), None);
    let error = refused.error.unwrap_or_default();
    let holder = launched.lock().unwrap().clone().expect("the hook ran");
    assert!(error.contains(&holder), "{error}");
    assert!(!error.contains("cancel"), "{error}");
    assert_eq!(
        stored(&state, &children[0]).await.workflow_run_id,
        Some(run_id)
    );
}

/// KT-2209 — a batch delete applies the rule of the delete of one discussion:
/// a child holding unsaved work refuses it whole, before any row goes, and
/// the refusal names that child. Once the work is gone, the delete removes
/// every child's worktree and branch.
#[tokio::test]
#[serial_test::parallel]
async fn deleting_a_batch_whose_child_holds_unsaved_work_is_refused_before_anything_goes() {
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Clean child", "Busy child"], None).await;
    let mut own = Vec::new();
    for child in &children {
        dispatch(&state, child).await;
        let disc = stored(&state, child).await;
        own.push((
            disc.workspace_path.expect("a worktree"),
            disc.worktree_branch.expect("a branch"),
        ));
    }
    let unsaved = std::path::Path::new(&own[1].0).join("unsaved.txt");
    std::fs::write(&unsaved, "work").unwrap();
    let run_id = stored(&state, &children[0])
        .await
        .workflow_run_id
        .expect("a batch run");

    let refused = delete_batch(&state, &run_id).await;
    assert!(!refused.success, "the batch delete was not refused");
    assert_refused_as(&refused, "batch_child_unsaved_work", Some("Busy child"));
    let error = refused.error.unwrap_or_default();
    assert!(
        error.contains("«Busy child»"),
        "the child is named: {error}"
    );
    assert_eq!(discussion_count(&state).await, 2, "no row was deleted");
    for (path, branch) in &own {
        assert!(std::path::Path::new(path).exists(), "{path} was removed");
        assert!(branch_exists(repo.path(), branch), "{branch} was removed");
    }

    // The work saved elsewhere, the delete goes through and leaves nothing.
    std::fs::remove_file(&unsaved).unwrap();
    let response = delete_batch(&state, &run_id).await;
    let deleted = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    assert_eq!(deleted.discussions_deleted, 2);
    assert!(
        deleted.kept_worktrees.is_empty(),
        "{:?}",
        deleted.kept_worktrees
    );
    assert_eq!(discussion_count(&state).await, 0);
    for (path, branch) in &own {
        assert!(!std::path::Path::new(path).exists(), "{path} stays");
        assert!(!branch_exists(repo.path(), branch), "{branch} stays");
    }
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2209 — a child whose agent still runs is never judged nor removed
/// while it may write: the batch delete is refused, nothing is cancelled.
#[tokio::test]
async fn deleting_a_batch_whose_child_agent_still_runs_is_refused() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Running child", "Idle child"], None).await;
    for child in &children {
        dispatch(&state, child).await;
    }
    // The registered cancel token of a run in progress, as its stream keeps it.
    let running = crate::CancelGuard::insert(&state.cancel_registry, children[0].clone());
    let run_id = stored(&state, &children[0])
        .await
        .workflow_run_id
        .expect("a batch run");

    let refused = delete_batch(&state, &run_id).await;
    assert!(!refused.success);
    // KT-2270 — the code's sentence names the child too, in the person's language.
    assert_refused_as(&refused, "batch_child_running", Some("Running child"));
    let error = refused.error.unwrap_or_default();
    assert!(
        error.contains("«Running child»") && error.contains("still running"),
        "{error}"
    );
    // A child without a title is named by the start of its id.
    let untitled = children[0].clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE discussions SET title = '' WHERE id = ?1",
                [&untitled],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let short: String = children[0].chars().take(8).collect();
    let refused = delete_batch(&state, &run_id).await;
    assert_refused_as(&refused, "batch_child_running", Some(&short));
    let error = refused.error.unwrap_or_default();
    assert!(error.contains(&format!("«{short}»")), "{error}");
    assert!(!running.token.is_cancelled(), "nothing was cancelled");
    assert_eq!(discussion_count(&state).await, 2);
    for child in &children {
        let path = stored(&state, child)
            .await
            .workspace_path
            .expect("a worktree");
        assert!(std::path::Path::new(&path).exists());
    }
}

/// Nothing a dispatch made is left: no worktree folder, no `kronn/*` branch.
fn assert_no_worktree_left(repo: &std::path::Path) {
    let left: Vec<_> = std::fs::read_dir(repo.join(".kronn/worktrees"))
        .map(|dir| {
            dir.filter_map(Result::ok)
                .map(|entry| entry.path())
                .collect()
        })
        .unwrap_or_default();
    assert!(left.is_empty(), "worktrees left behind: {left:?}");
    let branches = run_git(repo, &["branch", "--list", "kronn/*"]);
    assert!(branches.is_empty(), "branches left behind: {branches}");
}

/// Run `hook` once the dispatch of `id` has made its worktree, before it is
/// recorded.
fn after_worktree_made(
    id: &str,
    hook: impl FnOnce() -> futures::future::BoxFuture<'static, ()> + Send + 'static,
) {
    super::streaming::AFTER_WORKTREE_MADE
        .lock()
        .unwrap()
        .insert(id.to_string(), Box::new(hook));
}

/// KT-2209 — the batch is deleted while a child's dispatch is making its
/// worktree, before that worktree is recorded on the child's row: the row is
/// gone, so the worktree and its branch are removed and no agent starts. The
/// batch's own deleting transaction runs in that window (the delete handler
/// waits for the child's lock, which the dispatch holds there).
#[tokio::test]
async fn a_batch_deleted_while_a_child_makes_its_worktree_leaves_no_worktree_and_runs_no_agent() {
    use futures::FutureExt;
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Raced child"], None).await;
    let run_id = stored(&state, &children[0])
        .await
        .workflow_run_id
        .expect("a batch run");
    let deleting = state.clone();
    after_worktree_made(&children[0], move || {
        async move {
            deleting
                .db
                .with_conn(move |conn| {
                    crate::db::workflows::delete_batch_run_with_discussions(conn, &run_id)
                })
                .await
                .expect("the batch's rows are deleted");
        }
        .boxed()
    });

    let body = dispatch(&state, &children[0]).await;

    assert!(body.contains("event: error"), "{body}");
    assert!(
        body.contains("deleted while its worktree was being made"),
        "{body}"
    );
    assert_eq!(discussion_count(&state).await, 0);
    assert_no_worktree_left(repo.path());
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2209 — the worktree is made but cannot be recorded on the row: it is
/// removed with its branch, the person reads why, and no agent starts.
#[tokio::test]
async fn a_worktree_that_cannot_be_recorded_is_removed_and_no_agent_runs() {
    use futures::FutureExt;
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Unrecorded child"], None).await;
    let breaking = state.clone();
    after_worktree_made(&children[0], move || {
        async move {
            breaking
                .db
                .with_conn(|conn| {
                    conn.execute_batch(
                        "ALTER TABLE discussions RENAME COLUMN worktree_branch TO moved_branch;",
                    )?;
                    Ok(())
                })
                .await
                .unwrap();
        }
        .boxed()
    });

    let body = dispatch(&state, &children[0]).await;

    assert!(body.contains("could not be recorded"), "{body}");
    assert_no_worktree_left(repo.path());
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// Run `hook` once the dispatch of `id` has registered its cancel token,
/// before its last check.
fn before_start_check(
    id: &str,
    hook: impl FnOnce() -> futures::future::BoxFuture<'static, ()> + Send + 'static,
) {
    super::streaming::BEFORE_START_CHECK
        .lock()
        .unwrap()
        .insert(id.to_string(), Box::new(hook));
}

/// A batch child made an ordinary discussion (no Quick Prompt snapshot to
/// load), with no pending dispatch left and owed a reply: what a refused
/// start must clear. Its dispatch then reaches its last check.
async fn awaiting_child_without_dispatch(state: &AppState, id: &str) {
    let id = id.to_string();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE discussions SET originating_qp_id = NULL WHERE id = ?1",
                [&id],
            )?;
            conn.execute(
                "UPDATE agent_dispatch_jobs SET status = 'Cancelled' WHERE discussion_id = ?1",
                [&id],
            )?;
            crate::db::discussions::set_awaiting_agent(conn, &id, true)?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn awaiting_and_messages(state: &AppState, id: &str) -> (bool, Vec<String>) {
    let id = id.to_string();
    state
        .db
        .with_conn(move |conn| {
            let awaiting: bool = conn.query_row(
                "SELECT awaiting_agent FROM discussions WHERE id = ?1",
                [&id],
                |row| row.get(0),
            )?;
            let messages = conn
                .prepare("SELECT content FROM messages WHERE discussion_id = ?1")?
                .query_map([&id], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((awaiting, messages))
        })
        .await
        .unwrap()
}

/// KT-2209 — a discussion stopped once its token is registered, before its
/// last check, starts no agent: the person reads why in the discussion, and
/// it is no longer marked as owed a reply.
#[tokio::test]
async fn a_dispatch_stopped_before_its_start_check_runs_no_agent_and_says_so() {
    use futures::FutureExt;
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Stopped child"], None).await;
    awaiting_child_without_dispatch(&state, &children[0]).await;
    let (stopping, key) = (state.clone(), children[0].clone());
    before_start_check(&children[0], move || {
        async move {
            let token = stopping.cancel_registry.lock().unwrap().get(&key).cloned();
            token.expect("the dispatch registered its token").cancel();
        }
        .boxed()
    });

    let body = dispatch(&state, &children[0]).await;

    assert!(body.contains("stopped before its agent started"), "{body}");
    let (awaiting, messages) = awaiting_and_messages(&state, &children[0]).await;
    assert!(!awaiting, "the discussion is still marked as owed a reply");
    assert!(
        messages
            .iter()
            .any(|message| message.contains("stopped before its agent started")),
        "{messages:?}"
    );
}

/// KT-2209 — a discussion deleted once its token is registered, before its
/// last check, starts no agent.
#[tokio::test]
async fn a_dispatch_whose_row_goes_before_its_start_check_runs_no_agent() {
    use futures::FutureExt;
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Deleted child"], None).await;
    awaiting_child_without_dispatch(&state, &children[0]).await;
    let (deleting, id) = (state.clone(), children[0].clone());
    before_start_check(&children[0], move || {
        async move {
            deleting
                .db
                .with_conn(move |conn| {
                    conn.execute("DELETE FROM discussions WHERE id = ?1", [&id])?;
                    Ok(())
                })
                .await
                .unwrap();
        }
        .boxed()
    });

    let body = dispatch(&state, &children[0]).await;

    assert!(body.contains("deleted before its agent started"), "{body}");
    assert_eq!(discussion_count(&state).await, 0);
}

/// Run `hook` at `phase` of the delete of batch `run_id`.
fn in_batch_delete(
    run_id: &str,
    phase: super::crud::BatchDeletePhase,
    hook: impl FnOnce() -> futures::future::BoxFuture<'static, ()> + Send + 'static,
) {
    super::crud::BATCH_DELETE_HOOKS
        .lock()
        .unwrap()
        .insert((run_id.to_string(), phase), Box::new(hook));
}

/// How a child's live work is registered, as each kind of run registers it.
#[derive(Debug, Clone, Copy)]
enum LiveWork {
    /// A legacy stream: a token under the discussion's id.
    Stream,
    /// A durable reply: a token under its dispatch's id.
    Dispatch,
    /// An agent runtime registered under its dispatch's id.
    Runtime,
    /// A command resume job: a token under `agent-job:<id>`.
    CommandJob,
}

/// A resume job `job` of discussion `id`, as the backend stores one: a
/// command job carries the command it runs in the discussion's folder.
async fn resume_job(state: &AppState, id: &str, job: &str, kind: AgentResumeJobKind) {
    let (job_id, discussion) = (job.to_string(), id.to_string());
    state
        .db
        .with_conn(move |conn| {
            let spec = crate::core::quick_exec::QuickExecSpec {
                binary: "cargo".into(),
                argv: vec!["test".into()],
                cwd: std::env::temp_dir(),
                timeout_secs: Some(30),
                stdin: None,
                summariser: crate::core::quick_exec::Summariser::CargoTest,
            };
            crate::db::agent_jobs::create(
                conn,
                crate::db::agent_jobs::NewAgentResumeJob {
                    id: &job_id,
                    discussion_id: &discussion,
                    target_agent: &AgentType::ClaudeCode,
                    source_dispatch_job_id: None,
                    task_execution_id: None,
                    quick_exec_id: None,
                    kind,
                    dedupe_key: &job_id,
                    reason: "test",
                    command_spec: (kind == AgentResumeJobKind::Command).then_some(&spec),
                    scheduled_at: chrono::Utc::now(),
                    chain_depth: 0,
                    wake_budget: 1,
                },
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn resume_job_status(state: &AppState, job: &str) -> String {
    let job = job.to_string();
    state
        .db
        .with_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT status FROM agent_resume_jobs WHERE id = ?1",
                [&job],
                |row| row.get::<_, String>(0),
            )?)
        })
        .await
        .unwrap()
}

/// Register `work` for discussion `id`; returns the token, when it has one.
async fn register_live_work(
    state: &AppState,
    id: &str,
    work: LiveWork,
) -> Option<tokio_util::sync::CancellationToken> {
    let lookup = id.to_string();
    let dispatch = state
        .db
        .with_conn(move |conn| {
            Ok(
                crate::db::agent_dispatch::find_active_for_discussion(conn, &lookup)?
                    .map(|job| job.id),
            )
        })
        .await
        .unwrap();
    let key = match work {
        LiveWork::Stream => id.to_string(),
        LiveWork::Dispatch => dispatch.expect("a batch child has a dispatch"),
        LiveWork::Runtime => {
            let dispatch = dispatch.expect("a batch child has a dispatch");
            state
                .agent_runtime_registry
                .lock()
                .unwrap()
                .insert(dispatch, 1);
            return None;
        }
        LiveWork::CommandJob => {
            let job = format!("job-of-{id}");
            resume_job(state, id, &job, AgentResumeJobKind::Command).await;
            format!("agent-job:{job}")
        }
    };
    let token = tokio_util::sync::CancellationToken::new();
    state
        .cancel_registry
        .lock()
        .unwrap()
        .insert(key, token.clone());
    Some(token)
}

/// KT-2209 — live work registered on a child after the batch delete's first
/// check (seconds of git on a large batch) is seen by its last check, under
/// the children's start locks: the delete is refused, nothing is cancelled
/// nor deleted. Each way a child's work is registered counts.
#[tokio::test]
async fn work_started_after_the_first_check_refuses_the_batch_delete() {
    use futures::FutureExt;
    for work in [
        LiveWork::Stream,
        LiveWork::Dispatch,
        LiveWork::Runtime,
        LiveWork::CommandJob,
    ] {
        let (repo, _, _) = owner_checkout();
        let state = state_with_project(repo.path()).await;
        let children = isolated_batch(&state, &["Late child", "Quiet child"], None).await;
        let run_id = stored(&state, &children[0])
            .await
            .workflow_run_id
            .expect("a batch run");
        let token = std::sync::Arc::new(std::sync::Mutex::new(None));
        let (registering, child, slot) = (state.clone(), children[0].clone(), token.clone());
        in_batch_delete(
            &run_id,
            super::crud::BatchDeletePhase::BeforeStartLocks,
            move || {
                async move {
                    *slot.lock().unwrap() = register_live_work(&registering, &child, work).await;
                }
                .boxed()
            },
        );

        let refused = delete_batch(&state, &run_id).await;

        assert!(
            !refused.success,
            "{work:?}: the batch delete was not refused"
        );
        assert_eq!(
            refused.error_code.as_deref(),
            Some("batch_child_running"),
            "{work:?}"
        );
        assert_eq!(
            refused.error_params.get("child").map(String::as_str),
            Some("Late child"),
            "{work:?}"
        );
        let error = refused.error.unwrap_or_default();
        assert!(
            error.contains("«Late child»") && error.contains(super::crud::CHILD_AGENT_RUNNING),
            "{work:?}: {error}"
        );
        assert_eq!(discussion_count(&state).await, 2, "{work:?}");
        let token = token.lock().unwrap().clone();
        if let Some(token) = token {
            assert!(!token.is_cancelled(), "{work:?}: live work was cancelled");
        }
    }
}

/// KT-2209 — a resume job claimed once the batch delete's last check passed
/// (its token registered under `agent-job:<id>`) is cancelled with the rows:
/// as the delete of one discussion does, its job is cancelled and its token
/// signalled once the rows are gone.
#[tokio::test]
async fn a_resume_job_claimed_after_the_last_check_is_cancelled_with_the_batch() {
    use futures::FutureExt;
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Job child"], None).await;
    let run_id = stored(&state, &children[0])
        .await
        .workflow_run_id
        .expect("a batch run");
    let token = std::sync::Arc::new(std::sync::Mutex::new(None));
    let (registering, child, slot) = (state.clone(), children[0].clone(), token.clone());
    in_batch_delete(
        &run_id,
        super::crud::BatchDeletePhase::UnderStartLocks,
        move || {
            async move {
                *slot.lock().unwrap() =
                    register_live_work(&registering, &child, LiveWork::CommandJob).await;
            }
            .boxed()
        },
    );

    let deleted = delete_batch(&state, &run_id).await;

    assert!(deleted.success, "{:?}", deleted.error);
    assert_eq!(discussion_count(&state).await, 0);
    let token = token.lock().unwrap().clone().expect("a token");
    assert!(token.is_cancelled(), "the claimed job's token still runs");
    let registered = state
        .cancel_registry
        .lock()
        .unwrap()
        .contains_key(&format!("agent-job:job-of-{}", children[0]));
    assert!(!registered);
}

/// KT-2209 — a child whose branch holds a commit no other ref reaches keeps
/// that branch when the batch is deleted, and the response says so; its
/// worktree goes.
#[tokio::test]
#[serial_test::parallel]
async fn deleting_a_batch_keeps_a_childs_branch_with_unique_commits_and_says_so() {
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Committed child"], None).await;
    dispatch(&state, &children[0]).await;
    let disc = stored(&state, &children[0]).await;
    let (path, branch) = (
        disc.workspace_path.expect("a worktree"),
        disc.worktree_branch.expect("a branch"),
    );
    let worktree = std::path::Path::new(&path);
    std::fs::write(worktree.join("b.txt"), "work").unwrap();
    run_git(worktree, &["add", "b.txt"]);
    run_git(worktree, &["commit", "-q", "-m", "child work"]);
    let run_id = disc.workflow_run_id.expect("a batch run");

    let response = delete_batch(&state, &run_id).await;

    let deleted = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    assert_eq!(deleted.discussions_deleted, 1);
    assert!(
        deleted.kept_worktrees.is_empty(),
        "{:?}",
        deleted.kept_worktrees
    );
    assert_eq!(
        deleted.kept_branches.len(),
        1,
        "{:?}",
        deleted.kept_branches
    );
    assert!(
        deleted.kept_branches[0].contains(&branch),
        "{:?}",
        deleted.kept_branches
    );
    // KT-2270 — the same branch, its reason as a code with the commit.
    let head = run_git(repo.path(), &["rev-parse", &branch]);
    assert_eq!(deleted.kept.len(), 1, "{:?}", deleted.kept);
    let kept = &deleted.kept[0];
    assert_eq!(kept.kind, BatchDeleteKeptKind::Branch);
    assert_eq!(kept.branch.as_deref(), Some(branch.as_str()));
    assert_eq!(kept.detail, deleted.kept_branches[0]);
    match &kept.reason {
        BatchDeleteKeptReason::UnmergedCommit { commit } => {
            assert!(head.starts_with(commit.as_str()), "{commit} is not {head}")
        }
        other => panic!("{other:?}"),
    }
    assert!(!worktree.exists(), "{path} stays");
    assert!(branch_exists(repo.path(), &branch));
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2209 — « Stop the batch »: the run is cancelled, its pending children's
/// dispatches settled, and none is admitted afterwards.
#[tokio::test]
async fn a_stopped_batch_admits_no_child() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["First", "Second"], None).await;
    let run_id = stored(&state, &children[0])
        .await
        .workflow_run_id
        .expect("a batch run");
    let runnable_before = state
        .db
        .with_conn(|conn| crate::db::agent_dispatch::list_runnable_ids(conn, 10))
        .await
        .unwrap();
    assert!(
        !runnable_before.is_empty(),
        "the children wait for admission"
    );

    let stopped = crate::api::workflows::stop_batch_run(
        State(state.clone()),
        axum::extract::Path(run_id.clone()),
    )
    .await
    .0;

    assert!(stopped.success, "{:?}", stopped.error);
    let lookup = run_id.clone();
    let (runnable, status, active) = state
        .db
        .with_conn(move |conn| {
            let runnable = crate::db::agent_dispatch::list_runnable_ids(conn, 10)?;
            let status: String = conn.query_row(
                "SELECT status FROM workflow_runs WHERE id = ?1",
                [&lookup],
                |row| row.get(0),
            )?;
            let active: i64 = conn.query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs
                  WHERE status IN ('Pending', 'Running')",
                [],
                |row| row.get(0),
            )?;
            Ok((runnable, status, active))
        })
        .await
        .unwrap();
    assert!(
        runnable.is_empty(),
        "a child is still admitted: {runnable:?}"
    );
    assert_eq!(active, 0);
    assert_eq!(status, "Cancelled");
    for id in runnable_before {
        let claimed = state
            .db
            .with_conn(move |conn| crate::db::agent_dispatch::claim(conn, &id))
            .await
            .unwrap();
        assert!(claimed.is_none(), "a stopped child was admitted");
    }
}

/// KT-2209 — « Stop the batch » refuses a run that is no batch.
#[tokio::test]
async fn stopping_a_run_that_is_no_batch_is_refused() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let missing = crate::api::workflows::stop_batch_run(
        State(state.clone()),
        axum::extract::Path("no-such-run".to_string()),
    )
    .await
    .0;
    assert!(!missing.success);
    assert_eq!(missing.error_code.as_deref(), Some("not_found"));
}

/// KT-2209 — a batch child whose run is gone gets an error for its base, never
/// the default branch in place of the base its batch asked for.
#[tokio::test]
async fn a_batch_run_that_is_gone_gives_no_base() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let gone = state
        .db
        .with_conn(|conn| Ok(crate::db::workflows::batch_base_branch(conn, "run-gone").is_err()))
        .await
        .unwrap();
    assert!(gone);
}

/// KT-2209 — two dispatches of one Isolated discussion at once make one
/// worktree: the second reads the first one's back instead of making it again.
#[tokio::test]
async fn two_dispatches_of_one_isolated_discussion_make_one_worktree() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Twice"], None).await;
    let (first, second) = tokio::join!(
        dispatch(&state, &children[0]),
        dispatch(&state, &children[0])
    );
    for body in [&first, &second] {
        assert!(!body.contains("Unable to create"), "{body}");
    }
    let disc = stored(&state, &children[0]).await;
    let workspace = disc.workspace_path.expect("a worktree");
    assert!(std::path::Path::new(&workspace).exists());
    let made: Vec<_> = std::fs::read_dir(repo.path().join(".kronn/worktrees"))
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert_eq!(made.len(), 1, "{made:?}");
}

/// KT-2209 — an Isolated discussion with no project folder is refused, never
/// run in a scratch folder.
#[tokio::test]
async fn an_isolated_discussion_without_a_project_folder_does_not_run() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["No folder"], None).await;
    let id = children[0].clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE discussions SET project_id = NULL WHERE id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let body = dispatch(&state, &children[0]).await;
    assert!(body.contains("no project folder"), "{body}");
    assert_eq!(stored(&state, &children[0]).await.workspace_path, None);
}

/// KT-2209 — `POST /api/discussions` checks the workspace as a batch does:
/// a padded or unknown mode, Isolated with no project, or a base branch
/// without Isolated is refused, and nothing is stored.
#[tokio::test]
async fn an_invalid_workspace_is_refused_at_creation() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let requests = [
        serde_json::json!({"project_id": "p-iso", "workspace_mode": " Isolated "}),
        serde_json::json!({"project_id": "p-iso", "workspace_mode": "Sandbox"}),
        serde_json::json!({"project_id": null, "workspace_mode": "Isolated"}),
        serde_json::json!({"project_id": "p-iso", "workspace_mode": "Direct", "base_branch": "main"}),
    ];
    for fields in requests {
        let mut body = serde_json::json!({
            "title": "Invalid", "agent": "ClaudeCode", "language": "en",
            "initial_prompt": "Change a.txt",
        });
        body.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let request: CreateDiscussionRequest = serde_json::from_value(body).unwrap();
        let response = create(State(state.clone()), Json(request)).await;
        assert!(!response.0.success, "{fields} was accepted");
        assert_eq!(
            response.0.error_code.as_deref(),
            Some("validation"),
            "{fields}"
        );
    }
    assert_eq!(discussion_count(&state).await, 0);
}

/// KT-2209 — retrying an Isolated batch whose base no longer resolves is
/// refused before any child is made again.
#[tokio::test]
async fn retrying_an_isolated_batch_whose_base_is_gone_is_refused() {
    let (repo, _, _) = owner_checkout();
    run_git(repo.path(), &["checkout", "-q", "main"]);
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["From feature"], Some("feature")).await;
    run_git(repo.path(), &["branch", "-q", "-D", "feature"]);
    let run_id = stored(&state, &children[0])
        .await
        .workflow_run_id
        .expect("a batch run");
    let runs_before = run_count(&state).await;

    let response =
        crate::api::workflows::retry_batch_run(State(state.clone()), axum::extract::Path(run_id))
            .await;
    assert!(!response.0.success);
    // KT-2270 — coded: the interface words it in its own language.
    assert_eq!(
        response.0.error_code.as_deref(),
        Some("isolated_base_unresolved")
    );
    let error = response.0.error.unwrap_or_default();
    assert!(error.contains("feature"), "{error}");
    assert_eq!(
        run_count(&state).await,
        runs_before,
        "no run was made again"
    );
}

async fn run_count(state: &AppState) -> i64 {
    state
        .db
        .with_conn(|conn| {
            Ok(conn.query_row("SELECT COUNT(*) FROM workflow_runs", [], |row| row.get(0))?)
        })
        .await
        .unwrap()
}

/// KT-2209 — re-attaching hands back what is at the worktree's path only when
/// it is that branch's own worktree: a link placed there (to the main
/// checkout, say), or another branch's worktree, is refused.
#[test]
fn reattaching_refuses_a_link_or_another_branchs_worktree_at_the_path() {
    let (repo, _, _) = owner_checkout();
    let made = crate::core::worktree::create_discussion_worktree(repo.path(), "proj", "x", "main")
        .expect("worktree x");
    run_git(repo.path(), &["worktree", "remove", "-f", "-f", &made.path]);
    // A link needs no privilege on unix only; `kronn/x` exists either way.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(repo.path(), &made.path).unwrap();
        let refused = crate::core::worktree::reattach_worktree(repo.path(), "proj", "x", "kronn/x");
        assert!(refused.is_err(), "a link was handed back: {refused:?}");
        std::fs::remove_file(&made.path).unwrap();
    }

    let other = crate::core::worktree::create_discussion_worktree(repo.path(), "proj", "y", "main")
        .expect("worktree y");
    let refused = crate::core::worktree::reattach_worktree(repo.path(), "proj", "y", "kronn/x");
    assert!(
        refused.is_err(),
        "kronn/y's worktree was handed back for kronn/x: {refused:?}"
    );
    // Its own branch's worktree is handed back as before.
    let own = crate::core::worktree::reattach_worktree(repo.path(), "proj", "y", "kronn/y")
        .expect("its own worktree");
    assert!(same_dir(&own.path, std::path::Path::new(&other.path)));
}

/// KT-2209 — a batch delete refuses as the delete of one of its children
/// would: here a workflow run still works in a child's worktree. Nothing is
/// cancelled, deleted or removed.
#[tokio::test]
async fn deleting_a_batch_whose_child_worktree_a_run_still_uses_is_refused() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Used child", "Free child"], None).await;
    let mut paths = Vec::new();
    for child in &children {
        dispatch(&state, child).await;
        paths.push(
            stored(&state, child)
                .await
                .workspace_path
                .expect("a worktree"),
        );
    }
    let busy = paths[0].clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES ('wf-busy', 'Busy', '{}', '[]', 'now', 'now')",
                [],
            )?;
            conn.execute(
                "INSERT INTO workflow_runs (id, workflow_id, status, started_at, workspace_path)
                 VALUES ('run-busy', 'wf-busy', 'Running', 'now', ?1)",
                [&busy],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let run_id = stored(&state, &children[0])
        .await
        .workflow_run_id
        .expect("a batch run");

    let response = super::crud::delete_batch_run_and_worktrees(
        State(state.clone()),
        axum::extract::Path(run_id),
    )
    .await;
    assert!(!response.0.success, "the batch delete was not refused");
    assert_eq!(
        response.0.error_code.as_deref(),
        Some("batch_child_worktree_in_use")
    );
    assert!(response.0.error_params.contains_key("child"));
    let error = response.0.error.unwrap_or_default();
    assert!(error.contains("run-busy"), "{error}");
    assert_eq!(discussion_count(&state).await, 2, "no child was deleted");
    for path in &paths {
        assert!(std::path::Path::new(path).exists(), "{path} was removed");
    }
}

/// KT-2209 — a worktree started from a remote-tracking branch does not track
/// it: a bare `git pull` / `git push` in it never reaches that remote branch.
#[test]
fn a_worktree_from_a_remote_branch_has_no_upstream() {
    let (repo, main, _) = owner_checkout();
    // Whatever the machine's global git config says: without `--no-track`,
    // `always` makes the new branch track its base.
    run_git(repo.path(), &["config", "branch.autoSetupMerge", "always"]);
    let origin = repo.path().to_string_lossy().into_owned();
    run_git(repo.path(), &["remote", "add", "origin", &origin]);
    run_git(repo.path(), &["fetch", "-q", "origin"]);
    let made = crate::core::worktree::create_discussion_worktree(
        repo.path(),
        "proj",
        "remote-base",
        "origin/main",
    )
    .expect("the worktree is made");
    assert_eq!(
        run_git(std::path::Path::new(&made.path), &["rev-parse", "HEAD"]),
        main
    );
    let upstream = crate::core::cmd::git_cmd()
        .args(["rev-parse", "--abbrev-ref"])
        .arg(format!("{}@{{u}}", made.branch))
        .current_dir(repo.path())
        .output()
        .expect("git runs");
    assert!(
        !upstream.status.success(),
        "{} tracks {}",
        made.branch,
        String::from_utf8_lossy(&upstream.stdout)
    );
}

/// KT-2209 — only a batch run's trigger context gives its children a base.
#[tokio::test]
async fn only_a_batch_run_gives_a_worktree_base() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["From feature"], Some("feature")).await;
    let run_id = stored(&state, &children[0])
        .await
        .workflow_run_id
        .expect("a batch run");
    let (batch, other) = state
        .db
        .with_conn(move |conn| {
            let batch = crate::db::workflows::batch_base_branch(conn, &run_id)?;
            conn.execute(
                "UPDATE workflow_runs SET run_type = 'linear' WHERE id = ?1",
                [&run_id],
            )?;
            Ok((
                batch,
                crate::db::workflows::batch_base_branch(conn, &run_id)?,
            ))
        })
        .await
        .unwrap();
    assert_eq!(batch.as_deref(), Some("feature"));
    assert_eq!(
        other, None,
        "a linear run's base_branch is not a worktree base"
    );
}

#[tokio::test]
async fn retrying_an_isolated_batch_keeps_its_base_branch() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["From feature"], Some("feature")).await;
    let run_id = stored(&state, &children[0])
        .await
        .workflow_run_id
        .expect("a batch run");
    let base = state
        .db
        .with_conn(move |conn| {
            let retried = crate::db::batch_launch::retry_batch_run(conn, &run_id, None, None)?;
            crate::db::workflows::batch_base_branch(conn, &retried.run_id)
        })
        .await
        .unwrap();
    assert_eq!(base.as_deref(), Some("feature"));
}

#[test]
fn a_discussions_worktree_slug_comes_from_its_own_branch() {
    use crate::core::worktree::{discussion_worktree_slug, dispatch_worktree_slug};
    let slug = dispatch_worktree_slug("Fix the parser", "1a2b3c4d-5e6f");
    let branch = format!("kronn/{slug}");
    assert_eq!(
        discussion_worktree_slug("Fix the parser", Some(&branch)),
        slug
    );
    // A branch Kronn did not name, or none: the title, as before.
    assert_eq!(
        discussion_worktree_slug("Fix the parser", Some("feature/x")),
        "Fix the parser"
    );
    assert_eq!(
        discussion_worktree_slug("Fix the parser", None),
        "Fix the parser"
    );
}

async fn run_of(state: &AppState, id: &str) -> String {
    stored(state, id)
        .await
        .workflow_run_id
        .expect("a batch run")
}

/// Poll until `done` holds, for at most ten seconds.
async fn until(mut done: impl FnMut() -> bool) {
    for _ in 0..200 {
        if done() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("the condition never held");
}

/// KT-2209 (S1) — the start lock is what closes the window between a batch
/// delete's last check and its delete. The delete holds every child's start
/// lock past its last live check; a dispatch registers its token there, then
/// waits for the lock for its own last check. Once the delete has gone, the
/// dispatch finds its row gone: no agent starts. Without the lock on either
/// side, the dispatch checks while the row is still there and starts its
/// agent during the delete's pause.
#[tokio::test]
#[serial_test::parallel]
async fn a_dispatch_racing_the_batch_delete_waits_for_its_start_lock_and_runs_no_agent() {
    use futures::FutureExt;
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Raced start"], None).await;
    // Its worktree made by a first dispatch, so the racing one reaches its
    // start check without making one.
    dispatch(&state, &children[0]).await;
    awaiting_child_without_dispatch(&state, &children[0]).await;
    let run_id = run_of(&state, &children[0]).await;
    let (registered_tx, registered_rx) = tokio::sync::oneshot::channel::<()>();
    before_start_check(&children[0], move || {
        async move {
            let _ = registered_tx.send(());
        }
        .boxed()
    });
    let body = std::sync::Arc::new(tokio::sync::Mutex::new(None));
    let (racing, child, slot) = (state.clone(), children[0].clone(), body.clone());
    in_batch_delete(
        &run_id,
        super::crud::BatchDeletePhase::UnderStartLocks,
        move || {
            async move {
                let handle = tokio::spawn(async move { dispatch(&racing, &child).await });
                registered_rx
                    .await
                    .expect("the dispatch registered its token");
                // Room for a dispatch that does not wait for the lock to pass
                // its check and start its agent.
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
                *slot.lock().await = Some(handle);
            }
            .boxed()
        },
    );

    let deleted = delete_batch(&state, &run_id).await;

    assert!(deleted.success, "{:?}", deleted.error);
    let handle = body.lock().await.take().expect("the dispatch ran");
    let body = handle.await.unwrap();
    assert!(body.contains("deleted before its agent started"), "{body}");
    assert_eq!(discussion_count(&state).await, 0);
    assert_no_worktree_left(repo.path());
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2209 — « Stop the batch » stops all a child's work the batch delete
/// counts as live: every running dispatch (a room may run several), and its
/// resume jobs, a running command and a pending wake alike. The command's
/// token is signalled but stays registered until its process ends; then the
/// delete goes through. No stopped child is dispatched again.
#[tokio::test]
async fn stopping_a_batch_stops_every_dispatch_and_resume_job_of_its_children() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Commanding", "Waking"], None).await;
    let run_id = run_of(&state, &children[0]).await;
    // Two dispatches of the first child, their tokens registered: the running
    // one, and a pending one (one dispatch per room runs at a time).
    let child = children[0].clone();
    let dispatches = state
        .db
        .with_conn(move |conn| {
            let first = crate::db::agent_dispatch::find_active_for_discussion(conn, &child)?
                .expect("a batch child has a dispatch");
            crate::db::agent_dispatch::enqueue(
                conn,
                crate::db::agent_dispatch::NewAgentDispatchJob {
                    id: "second-dispatch",
                    discussion_id: &child,
                    trigger_message_id: &first.trigger_message_id,
                    trigger_sort_order: first.trigger_sort_order,
                    dedupe_key: "second-dispatch",
                    agent_override: None,
                    chain_prompt_ids: &[],
                    batch_item: None,
                    group_id: None,
                    group_concurrency_limit: None,
                },
            )?;
            conn.execute(
                "UPDATE agent_dispatch_jobs SET status = 'Running' WHERE id = ?1",
                [&first.id],
            )?;
            Ok(vec![first.id, "second-dispatch".to_string()])
        })
        .await
        .unwrap();
    let dispatch_tokens: Vec<_> = dispatches
        .iter()
        .map(|id| crate::CancelGuard::insert(&state.cancel_registry, id.clone()))
        .collect();
    resume_job(
        &state,
        &children[0],
        "command-job",
        AgentResumeJobKind::Command,
    )
    .await;
    let command = tokio_util::sync::CancellationToken::new();
    state
        .cancel_registry
        .lock()
        .unwrap()
        .insert("agent-job:command-job".into(), command.clone());
    resume_job(&state, &children[1], "wake-job", AgentResumeJobKind::Wake).await;

    let stopped = crate::api::workflows::stop_batch_run(
        State(state.clone()),
        axum::extract::Path(run_id.clone()),
    )
    .await
    .0;

    assert!(stopped.success, "{:?}", stopped.error);
    for guard in &dispatch_tokens {
        assert!(guard.token.is_cancelled(), "a running dispatch still runs");
    }
    assert!(command.is_cancelled(), "the command still runs");
    assert_eq!(resume_job_status(&state, "command-job").await, "Cancelled");
    assert_eq!(resume_job_status(&state, "wake-job").await, "Cancelled");
    let runnable = state
        .db
        .with_conn(|conn| crate::db::agent_dispatch::list_runnable_ids(conn, 10))
        .await
        .unwrap();
    assert!(
        runnable.is_empty(),
        "a child is still admitted: {runnable:?}"
    );

    // Until its process has ended, the command still counts as live work.
    drop(dispatch_tokens);
    let refused = delete_batch(&state, &run_id).await;
    assert_eq!(
        refused.error_code.as_deref(),
        Some("batch_child_running"),
        "{:?}",
        refused.error
    );
    state
        .cancel_registry
        .lock()
        .unwrap()
        .remove("agent-job:command-job");
    let deleted = delete_batch(&state, &run_id).await;
    assert!(deleted.success, "{:?}", deleted.error);
    assert_eq!(discussion_count(&state).await, 0);
}

/// KT-2209 — a batch delete refused in its transaction (a child's worktree
/// changed since its checks) changes nothing: no row goes, no resume job is
/// cancelled, no token is signalled, every worktree stays.
#[tokio::test]
#[serial_test::parallel]
async fn a_batch_delete_refused_in_its_transaction_changes_nothing() {
    use futures::FutureExt;
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Moved child", "Other child"], None).await;
    let mut paths = Vec::new();
    for child in &children {
        dispatch(&state, child).await;
        paths.push(
            stored(&state, child)
                .await
                .workspace_path
                .expect("a worktree"),
        );
    }
    let run_id = run_of(&state, &children[0]).await;
    resume_job(
        &state,
        &children[1],
        "pending-job",
        AgentResumeJobKind::Wake,
    )
    .await;
    let run_token = crate::CancelGuard::insert(&state.cancel_registry, run_id.clone());
    let (moving, child) = (state.clone(), children[0].clone());
    in_batch_delete(
        &run_id,
        super::crud::BatchDeletePhase::UnderStartLocks,
        move || {
            async move {
                moving
                    .db
                    .with_conn(move |conn| {
                        conn.execute(
                            "UPDATE discussions SET workspace_path = workspace_path || '-moved'
                              WHERE id = ?1",
                            [&child],
                        )?;
                        Ok(())
                    })
                    .await
                    .unwrap();
            }
            .boxed()
        },
    );

    let refused = delete_batch(&state, &run_id).await;

    assert!(!refused.success);
    assert_refused_as(
        &refused,
        "batch_child_worktree_changed",
        Some("Moved child"),
    );
    let error = refused.error.unwrap_or_default();
    assert!(
        error.contains("«Moved child»") && error.contains("changed since"),
        "{error}"
    );
    assert_eq!(discussion_count(&state).await, 2);
    assert_eq!(resume_job_status(&state, "pending-job").await, "Pending");
    assert!(
        !run_token.token.is_cancelled(),
        "the run's token was signalled"
    );
    for path in &paths {
        assert!(std::path::Path::new(path).exists(), "{path} was removed");
    }
}

/// KT-2209 — `DELETE /api/workflow-runs/{id}` on a run that is no batch is
/// refused before anything changes: its discussion's token runs on, its
/// resume job stays pending. « Stop the batch » refuses it the same way.
#[tokio::test]
async fn a_linear_run_is_refused_by_the_batch_delete_and_stop_before_any_change() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Linear child"], None).await;
    let run_id = run_of(&state, &children[0]).await;
    let lookup = run_id.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE workflow_runs SET run_type = 'linear' WHERE id = ?1",
                [&lookup],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    resume_job(&state, &children[0], "linear-job", AgentResumeJobKind::Wake).await;
    let token = crate::CancelGuard::insert(&state.cancel_registry, children[0].clone());

    let refused = delete_batch(&state, &run_id).await;
    let stopped = crate::api::workflows::stop_batch_run(
        State(state.clone()),
        axum::extract::Path(run_id.clone()),
    )
    .await
    .0;

    for response in [refused.error_code, stopped.error_code] {
        assert_eq!(response.as_deref(), Some("validation"));
    }
    assert!(
        !token.token.is_cancelled(),
        "the child's token was signalled"
    );
    assert_eq!(resume_job_status(&state, "linear-job").await, "Pending");
    assert_eq!(discussion_count(&state).await, 1);
}

/// KT-2209 — a child with no worktree at the delete's first look, which gets
/// one and writes in it before the delete takes its locks, is judged under
/// the locks: its unsaved work refuses the whole delete, as the delete of
/// that discussion alone would.
#[tokio::test]
#[serial_test::parallel]
async fn a_worktree_attached_after_the_first_look_is_judged_before_the_delete() {
    use futures::FutureExt;
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Late worktree"], None).await;
    let run_id = run_of(&state, &children[0]).await;
    let (attaching, child) = (state.clone(), children[0].clone());
    in_batch_delete(
        &run_id,
        super::crud::BatchDeletePhase::BeforeStartLocks,
        move || {
            async move {
                dispatch(&attaching, &child).await;
                let path = stored(&attaching, &child)
                    .await
                    .workspace_path
                    .expect("a worktree");
                std::fs::write(std::path::Path::new(&path).join("late.txt"), "work").unwrap();
            }
            .boxed()
        },
    );

    let refused = delete_batch(&state, &run_id).await;

    assert!(!refused.success, "the dirty worktree was deleted");
    assert_refused_as(&refused, "batch_child_unsaved_work", Some("Late worktree"));
    let error = refused.error.unwrap_or_default();
    assert!(error.contains("«Late worktree»"), "{error}");
    assert_eq!(discussion_count(&state).await, 1);
    let path = stored(&state, &children[0])
        .await
        .workspace_path
        .expect("a worktree");
    assert!(std::path::Path::new(&path).join("late.txt").exists());
}

/// KT-2209 — a dispatch dropped while git makes its worktree (its client
/// gone) leaves the provisioning to its own task: the lock stays held while
/// git runs, then the worktree is recorded on the row, and the lock goes.
#[tokio::test]
async fn a_dispatch_dropped_while_its_worktree_is_made_still_records_it() {
    use futures::FutureExt;
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Dropped dispatch"], None).await;
    let (made_tx, made_rx) = tokio::sync::oneshot::channel::<()>();
    let (gate_tx, gate_rx) = tokio::sync::oneshot::channel::<()>();
    after_worktree_made(&children[0], move || {
        async move {
            let _ = made_tx.send(());
            let _ = gate_rx.await;
        }
        .boxed()
    });
    let (dispatching, child) = (state.clone(), children[0].clone());
    let handle = tokio::spawn(async move { dispatch(&dispatching, &child).await });
    made_rx.await.expect("the worktree was made");

    handle.abort();
    let _ = handle.await;
    assert_eq!(
        super::streaming::provisioning_lock_users(&children[0]),
        1,
        "the lock went while the provisioning still runs"
    );
    gate_tx.send(()).unwrap();
    let id = children[0].clone();
    until(|| super::streaming::provisioning_lock_users(&id) == 0).await;

    let disc = stored(&state, &children[0]).await;
    let path = disc.workspace_path.expect("the worktree was recorded");
    assert!(std::path::Path::new(&path).is_dir());
    assert!(disc.worktree_branch.is_some());
}

/// KT-2209 — a waiter dropped before it got a discussion's lock leaves no
/// live entry, and the lock is free once its holder lets go.
#[tokio::test]
async fn a_dropped_waiter_leaves_no_provisioning_lock_behind() {
    let id = "waiter-leak";
    let held = crate::core::worktree::ProvisioningLock::acquire(id).await;
    let waiter = tokio::spawn(crate::core::worktree::ProvisioningLock::acquire(id));
    until(|| crate::core::worktree::provisioning_lock_users(id) == 2).await;
    waiter.abort();
    assert!(waiter.await.is_err(), "the waiter got the lock");
    assert_eq!(crate::core::worktree::provisioning_lock_users(id), 1);
    drop(held);
    assert_eq!(crate::core::worktree::provisioning_lock_users(id), 0);
    let again = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        crate::core::worktree::ProvisioningLock::acquire(id),
    )
    .await;
    assert!(again.is_ok(), "the lock was left taken");
}

/// KT-2209 — « Stop the batch » lands while a claimed dispatch makes its
/// child's worktree, before it registers its token: Stop finds no token and
/// settles the dispatch Cancelled. The dispatch's last check, under the start
/// lock, sees its row no longer Running: no agent starts, and the person
/// reads that the discussion was stopped.
#[tokio::test]
async fn a_dispatch_stopped_before_it_registers_its_token_runs_no_agent() {
    use futures::FutureExt;
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Stopped early"], None).await;
    let run_id = run_of(&state, &children[0]).await;
    let child = children[0].clone();
    let dispatch_id = state
        .db
        .with_conn(move |conn| {
            let job = crate::db::agent_dispatch::find_active_for_discussion(conn, &child)?
                .expect("a batch child has a dispatch");
            crate::db::agent_dispatch::claim(conn, &job.id)?.expect("the dispatch is claimed");
            // An ordinary discussion: no Quick Prompt snapshot to load.
            conn.execute(
                "UPDATE discussions SET originating_qp_id = NULL WHERE id = ?1",
                [&child],
            )?;
            Ok(job.id)
        })
        .await
        .unwrap();
    let (stopping, run) = (state.clone(), run_id.clone());
    after_worktree_made(&children[0], move || {
        async move {
            let stopped =
                crate::api::workflows::stop_batch_run(State(stopping), axum::extract::Path(run))
                    .await
                    .0;
            assert!(stopped.success, "{:?}", stopped.error);
        }
        .boxed()
    });

    let (sse, _completion) = super::streaming::make_agent_stream_tracked(
        state.clone(),
        children[0].clone(),
        None,
        None,
        dispatch_id.clone(),
    )
    .await;
    let body = axum::body::to_bytes(sse.into_response().into_body(), usize::MAX)
        .await
        .expect("collect SSE body");
    let body = String::from_utf8_lossy(&body);

    assert!(body.contains("stopped before its agent started"), "{body}");
    let (status, started): (String, Option<String>) = state
        .db
        .with_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT status, agent_started_at FROM agent_dispatch_jobs WHERE id = ?1",
                [&dispatch_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(status, "Cancelled");
    assert_eq!(started, None, "an agent started");
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2209 — an MCP `schedule_wake` already in flight when « Stop the batch »
/// ran lands afterwards: its job is cancelled when the runner claims it, with
/// no completion dispatch, so the stopped child is never dispatched again.
#[tokio::test]
async fn a_wake_scheduled_while_its_batch_stops_dispatches_nothing() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Waking late"], None).await;
    let run_id = run_of(&state, &children[0]).await;
    let stopped =
        crate::api::workflows::stop_batch_run(State(state.clone()), axum::extract::Path(run_id))
            .await
            .0;
    assert!(stopped.success, "{:?}", stopped.error);

    // The handler that was in flight when Stop ran finishes now.
    let (wake, _) = crate::api::agent_jobs::schedule_wake(
        &state,
        crate::api::agent_jobs::NativeAgentJobCaller {
            discussion_id: &children[0],
            agent_type: &AgentType::ClaudeCode,
            source_dispatch_job_id: None,
            workspace_root: None,
        },
        ScheduleAgentWakeRequest {
            delay_seconds: 1,
            reason: "check the build".into(),
            dedupe_key: "late-wake".into(),
            task_execution_id: None,
        },
    )
    .await
    .expect("the wake is stored");
    let job = wake.id.clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE agent_resume_jobs SET scheduled_at = ?2 WHERE id = ?1",
                rusqlite::params![job, chrono::Utc::now().to_rfc3339()],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    crate::api::agent_jobs::run_job_for_tests(state.clone(), wake.id.clone()).await;

    assert_eq!(resume_job_status(&state, &wake.id).await, "Cancelled");
    let child = children[0].clone();
    let active: i64 = state
        .db
        .with_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs
                  WHERE discussion_id = ?1 AND status IN ('Pending', 'Running')",
                [&child],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(active, 0, "the stopped child was dispatched again");
}

/// KT-2209 — a resume job claimed before Stop settled the run (it landed
/// between Stop's job cancel and the run's settlement) settles Cancelled with
/// no completion dispatch once the batch is stopped.
#[tokio::test]
async fn a_resume_job_settled_after_its_batch_stopped_dispatches_nothing() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Settling late"], None).await;
    let run_id = run_of(&state, &children[0]).await;
    resume_job(&state, &children[0], "late-claim", AgentResumeJobKind::Wake).await;
    let claimed = state
        .db
        .with_conn(|conn| crate::db::agent_jobs::claim(conn, "late-claim"))
        .await
        .unwrap()
        .expect("claimed before Stop");
    let stopped =
        crate::api::workflows::stop_batch_run(State(state.clone()), axum::extract::Path(run_id))
            .await
            .0;
    assert!(stopped.success, "{:?}", stopped.error);
    // Stop's job cancel ran before this job was claimed: it is Running again.
    state
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE agent_resume_jobs SET status = 'Running' WHERE id = 'late-claim'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();

    let dispatched = state
        .db
        .with_conn(move |conn| {
            crate::api::agent_jobs::settle_and_dispatch_for_tests(conn, &claimed)
        })
        .await
        .unwrap();

    assert_eq!(dispatched, None, "a completion dispatch was made");
    assert_eq!(resume_job_status(&state, "late-claim").await, "Cancelled");
}

/// KT-2209 — « Stop the batch » against a claimed dispatch that registers its
/// token only once Stop has taken the registered tokens. Stop settles the
/// dispatch rows Cancelled before it takes the tokens, so the dispatch's start
/// check reads its row Cancelled and no agent starts. When Stop took the
/// tokens first and settled the rows after, the row still read Running at the
/// check and an agent started with a token nobody cancelled.
#[tokio::test]
async fn a_dispatch_registering_after_stop_took_the_tokens_runs_no_agent() {
    use futures::FutureExt;
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Registers late"], None).await;
    let run_id = run_of(&state, &children[0]).await;
    let child = children[0].clone();
    let dispatch_id = state
        .db
        .with_conn(move |conn| {
            let job = crate::db::agent_dispatch::find_active_for_discussion(conn, &child)?
                .expect("a batch child has a dispatch");
            crate::db::agent_dispatch::claim(conn, &job.id)?.expect("the dispatch is claimed");
            conn.execute(
                "UPDATE discussions SET originating_qp_id = NULL WHERE id = ?1",
                [&child],
            )?;
            Ok(job.id)
        })
        .await
        .unwrap();

    let (go_tx, go_rx) = tokio::sync::oneshot::channel::<()>();
    let (checked_tx, checked_rx) = tokio::sync::oneshot::channel::<()>();
    let (stopped_tx, stopped_rx) = tokio::sync::oneshot::channel::<Option<String>>();
    // 2. Stop has taken the tokens: the dispatch goes on, registers its token
    //    and makes its start check; Stop signals what it took only after.
    crate::workflows::cancellation::AFTER_TOKENS_TAKEN
        .lock()
        .unwrap()
        .insert(
            run_id.clone(),
            Box::new(move || {
                async move {
                    let _ = go_tx.send(());
                    let _ =
                        tokio::time::timeout(std::time::Duration::from_secs(60), checked_rx).await;
                }
                .boxed()
            }),
        );
    // 3. The start check has decided.
    super::streaming::AFTER_START_CHECK.lock().unwrap().insert(
        children[0].clone(),
        Box::new(move || {
            async move {
                let _ = checked_tx.send(());
            }
            .boxed()
        }),
    );
    // 1. The dispatch has made its worktree, not yet registered its token:
    //    Stop runs now, and the dispatch waits until Stop has taken the tokens.
    let (stopping, run) = (state.clone(), run_id.clone());
    after_worktree_made(&children[0], move || {
        async move {
            tokio::spawn(async move {
                let stopped = crate::api::workflows::stop_batch_run(
                    State(stopping),
                    axum::extract::Path(run),
                )
                .await
                .0;
                let _ = stopped_tx.send((!stopped.success).then(|| format!("{:?}", stopped.error)));
            });
            let _ = tokio::time::timeout(std::time::Duration::from_secs(60), go_rx).await;
        }
        .boxed()
    });

    let (sse, _completion) = super::streaming::make_agent_stream_tracked(
        state.clone(),
        children[0].clone(),
        None,
        None,
        dispatch_id.clone(),
    )
    .await;
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(120),
        axum::body::to_bytes(sse.into_response().into_body(), usize::MAX),
    )
    .await
    .expect("the stream ends")
    .expect("collect SSE body");
    let body = String::from_utf8_lossy(&body);

    let stop_error = stopped_rx.await.expect("Stop answered");
    assert_eq!(stop_error, None, "Stop failed");
    assert!(body.contains("stopped before its agent started"), "{body}");
    let (status, started): (String, Option<String>) = state
        .db
        .with_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT status, agent_started_at FROM agent_dispatch_jobs WHERE id = ?1",
                [&dispatch_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(status, "Cancelled");
    assert_eq!(started, None, "an agent started");
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2209 — a resume job made and claimed while « Stop the batch » runs, once
/// the run is marked stopped and before the children's jobs are cancelled:
/// its claim is refused, so its command never starts. When Stop cancelled the
/// jobs first and marked the run after, such a job was claimed while the run
/// still read Running, missed the cancel, and its token, registered after
/// Stop signalled the jobs' tokens, was never signalled: its command ran to
/// the end.
#[tokio::test]
async fn a_resume_job_claimed_while_its_batch_stops_never_runs() {
    use futures::FutureExt;
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Claims late"], None).await;
    let run_id = run_of(&state, &children[0]).await;
    let (claimed_tx, claimed_rx) = tokio::sync::oneshot::channel();
    let (claiming, child) = (state.clone(), children[0].clone());
    crate::api::workflows::STOP_BATCH_BETWEEN_PHASES
        .lock()
        .unwrap()
        .insert(
            run_id.clone(),
            Box::new(move || {
                async move {
                    resume_job(&claiming, &child, "gap-claim", AgentResumeJobKind::Command).await;
                    let claimed =
                        crate::api::agent_jobs::claim_with_token_for_tests(&claiming, "gap-claim")
                            .await;
                    let _ = claimed_tx.send(claimed);
                }
                .boxed()
            }),
        );

    let stopped =
        crate::api::workflows::stop_batch_run(State(state.clone()), axum::extract::Path(run_id))
            .await
            .0;
    assert!(stopped.success, "{:?}", stopped.error);

    let claimed = claimed_rx.await.expect("the hook ran");
    if let Some((_, guard)) = &claimed {
        assert!(
            guard.token.is_cancelled(),
            "a job claimed during Stop holds a token nobody signalled: its command runs"
        );
    }
    assert!(claimed.is_none(), "a job was claimed in a stopped batch");
    assert_eq!(resume_job_status(&state, "gap-claim").await, "Cancelled");
}

/// KT-2209 — a claim for a job whose `agent-job:` key is already held (another
/// runner task is claiming or running it) claims nothing: the job stays
/// Pending and the held token stays the registry's. With a plain `insert`,
/// this claim replaced the holder's token, then its own guard removed the key.
#[tokio::test]
async fn a_claim_for_a_job_whose_token_is_held_claims_nothing() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Held job"], None).await;
    resume_job(
        &state,
        &children[0],
        "held-job",
        AgentResumeJobKind::Command,
    )
    .await;
    let held = crate::CancelGuard::try_insert(&state.cancel_registry, "agent-job:held-job")
        .expect("the key is free");

    let claimed = crate::api::agent_jobs::claim_with_token_for_tests(&state, "held-job").await;
    assert!(
        claimed.is_none(),
        "a second task claimed a job whose key is held"
    );
    drop(claimed);

    assert_eq!(resume_job_status(&state, "held-job").await, "Pending");
    let registered = state
        .cancel_registry
        .lock()
        .unwrap()
        .get("agent-job:held-job")
        .cloned()
        .expect("the held token left the registry");
    registered.cancel();
    assert!(
        held.token.is_cancelled(),
        "the registry's token is no longer the holder's"
    );
}

/// KT-2209 — once a claim wins, a second, refused claim of the same job leaves
/// the winner's token in the registry: cancelling `agent-job:<id>` (as Stop,
/// the deletes and the agent tools do) still stops the winner's command.
#[tokio::test]
async fn a_refused_second_claim_leaves_the_winners_token_cancellable() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Claimed twice"], None).await;
    resume_job(
        &state,
        &children[0],
        "twice-job",
        AgentResumeJobKind::Command,
    )
    .await;

    let (_, winner) = crate::api::agent_jobs::claim_with_token_for_tests(&state, "twice-job")
        .await
        .expect("the first claim wins");
    let second = crate::api::agent_jobs::claim_with_token_for_tests(&state, "twice-job").await;
    assert!(second.is_none(), "the job was claimed twice");
    drop(second);

    assert_eq!(resume_job_status(&state, "twice-job").await, "Running");
    let registered = state
        .cancel_registry
        .lock()
        .unwrap()
        .get("agent-job:twice-job")
        .cloned()
        .expect("the refused claim removed the winner's key");
    registered.cancel();
    assert!(
        winner.token.is_cancelled(),
        "cancelling agent-job:<id> no longer reaches the winner's command"
    );
}

/// KT-2209 — the `disc_git` actions that re-attach a discussion's worktree
/// (re-lock, test mode in and out) wait for its provisioning lock: none of
/// them runs beside a dispatch making that worktree or a batch delete
/// removing it. Each answers only once the lock is let go.
#[tokio::test]
async fn re_attaching_disc_git_actions_wait_for_the_discussions_lock() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let id = "disc-git-locked".to_string();
    type Action = futures::future::BoxFuture<'static, ()>;
    let actions: Vec<(&str, Action)> = {
        use futures::FutureExt;
        let (a, b, c) = (state.clone(), state.clone(), state.clone());
        let (ia, ib, ic) = (id.clone(), id.clone(), id.clone());
        vec![
            (
                "worktree_lock",
                async move {
                    let _ = crate::api::disc_git::worktree_lock(State(a), axum::extract::Path(ia))
                        .await;
                }
                .boxed(),
            ),
            (
                "test_mode_enter",
                async move {
                    let _ = crate::api::disc_git::test_mode_enter(
                        State(b),
                        axum::extract::Path(ib),
                        Json(Default::default()),
                    )
                    .await;
                }
                .boxed(),
            ),
            (
                "test_mode_exit",
                async move {
                    let _ = crate::api::disc_git::test_mode_exit(State(c), axum::extract::Path(ic))
                        .await;
                }
                .boxed(),
            ),
        ]
    };
    for (name, action) in actions {
        let held = crate::core::worktree::ProvisioningLock::acquire(&id).await;
        let mut handle = tokio::spawn(action);
        let waited = tokio::time::timeout(std::time::Duration::from_millis(300), &mut handle).await;
        assert!(waited.is_err(), "{name} ran while the lock was held");
        drop(held);
        tokio::time::timeout(std::time::Duration::from_secs(10), handle)
            .await
            .unwrap_or_else(|_| panic!("{name} never ran once the lock was free"))
            .unwrap();
    }
}

/// KT-2209 — two legacy children naming one worktree (made before worktree
/// names held the discussion id): the batch delete judges and removes it
/// once, with its branch, and reports nothing kept. Removing it a second time
/// failed and listed the gone worktree as kept.
#[tokio::test]
#[serial_test::parallel]
async fn two_children_sharing_one_worktree_have_it_removed_once() {
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Legacy one", "Legacy two"], None).await;
    dispatch(&state, &children[0]).await;
    let first = stored(&state, &children[0]).await;
    let (path, branch) = (
        first.workspace_path.clone().expect("a worktree"),
        first.worktree_branch.clone().expect("a branch"),
    );
    let (twin, shared_path, shared_branch) = (children[1].clone(), path.clone(), branch.clone());
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE discussions SET workspace_path = ?2, worktree_branch = ?3 WHERE id = ?1",
                rusqlite::params![twin, shared_path, shared_branch],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let run_id = run_of(&state, &children[0]).await;

    let deleted = delete_batch(&state, &run_id).await;

    assert!(deleted.success, "{:?}", deleted.error);
    let deleted = deleted.data.expect("a response");
    assert!(
        deleted.kept_worktrees.is_empty(),
        "{:?}",
        deleted.kept_worktrees
    );
    assert!(
        deleted.kept_branches.is_empty(),
        "{:?}",
        deleted.kept_branches
    );
    assert!(!std::path::Path::new(&path).exists(), "the worktree stayed");
    assert!(!branch_exists(repo.path(), &branch), "the branch stayed");
    assert_no_worktree_left(repo.path());
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// Point `outside`'s row at `path`, as a same-slug reuse (KT-1811) or a
/// re-attach records a worktree another discussion already has.
async fn share_worktree(state: &AppState, outside: &str, path: &str) {
    let (outside, path) = (outside.to_string(), path.to_string());
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE discussions SET workspace_path = ?2 WHERE id = ?1",
                rusqlite::params![outside, path],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

/// What a batch delete says it kept of a worktree a discussion outside the
/// batch shares: the sentence the delete of one discussion gives, and the
/// same as a code naming that discussion. The worktree and its branch stay.
fn assert_shared_worktree_kept(
    deleted: &crate::api::workflows::DeletedBatchResponse,
    path: &str,
    branch: &str,
    outside: &str,
    repo: &std::path::Path,
) {
    assert_eq!(
        deleted.kept_worktrees,
        vec![format!(
            "worktree kept at {path}: it is also the worktree of discussion(s) {outside}"
        )]
    );
    assert!(
        deleted.kept_branches.is_empty(),
        "{:?}",
        deleted.kept_branches
    );
    assert_eq!(
        deleted.kept,
        vec![BatchDeleteKept {
            kind: BatchDeleteKeptKind::Worktree,
            path: Some(path.to_string()),
            branch: None,
            reason: BatchDeleteKeptReason::SharedWorktree {
                discussions: vec![outside.to_string()],
            },
            detail: deleted.kept_worktrees[0].clone(),
        }]
    );
    assert!(
        std::path::Path::new(path).exists(),
        "the shared worktree went"
    );
    assert!(branch_exists(repo, branch), "its branch went");
}

/// KT-2270 — a child's worktree that a discussion outside the batch also
/// names is kept, as the delete of one discussion keeps it, and the response
/// says so with that discussion. It was kept silently.
#[tokio::test]
async fn deleting_a_batch_keeps_a_worktree_shared_outside_it_and_says_so() {
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Shared child"], None).await;
    let outside = isolated_batch(&state, &["Outside"], None).await.remove(0);
    dispatch(&state, &children[0]).await;
    let child = stored(&state, &children[0]).await;
    let (path, branch) = (
        child.workspace_path.expect("a worktree"),
        child.worktree_branch.expect("a branch"),
    );
    share_worktree(&state, &outside, &path).await;
    let run_id = run_of(&state, &children[0]).await;

    let response = delete_batch(&state, &run_id).await;

    let deleted = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    assert_eq!(deleted.discussions_deleted, 1);
    assert_shared_worktree_kept(&deleted, &path, &branch, &outside, repo.path());
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2270 — a discussion outside the batch that takes a child's worktree
/// after the delete judged it keeps that worktree, and the response says so.
#[tokio::test]
#[serial_test::parallel]
async fn a_worktree_shared_during_a_batch_delete_is_kept_and_said() {
    use futures::FutureExt;
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Judged child"], None).await;
    let outside = isolated_batch(&state, &["Late sharer"], None)
        .await
        .remove(0);
    dispatch(&state, &children[0]).await;
    let child = stored(&state, &children[0]).await;
    let (path, branch) = (
        child.workspace_path.expect("a worktree"),
        child.worktree_branch.expect("a branch"),
    );
    let run_id = run_of(&state, &children[0]).await;
    let (sharing, sharer, shared) = (state.clone(), outside.clone(), path.clone());
    in_batch_delete(
        &run_id,
        super::crud::BatchDeletePhase::UnderStartLocks,
        move || async move { share_worktree(&sharing, &sharer, &shared).await }.boxed(),
    );

    let response = delete_batch(&state, &run_id).await;

    let deleted = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    assert_eq!(deleted.discussions_deleted, 1);
    assert_shared_worktree_kept(&deleted, &path, &branch, &outside, repo.path());
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2270 — a discussion that shared a child's worktree when the delete
/// judged it, and left it before the removal, is not named: the worktree goes.
#[tokio::test]
#[serial_test::parallel]
async fn a_sharer_gone_before_the_removal_is_not_named_and_the_worktree_goes() {
    use futures::FutureExt;
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Left child"], None).await;
    let outside = isolated_batch(&state, &["Leaving"], None).await.remove(0);
    dispatch(&state, &children[0]).await;
    let child = stored(&state, &children[0]).await;
    let (path, branch) = (
        child.workspace_path.expect("a worktree"),
        child.worktree_branch.expect("a branch"),
    );
    share_worktree(&state, &outside, &path).await;
    let run_id = run_of(&state, &children[0]).await;
    let (leaving, sharer) = (state.clone(), outside.clone());
    in_batch_delete(
        &run_id,
        super::crud::BatchDeletePhase::UnderStartLocks,
        move || {
            async move {
                leaving
                    .db
                    .with_conn(move |conn| {
                        conn.execute(
                            "UPDATE discussions SET workspace_path = NULL WHERE id = ?1",
                            [&sharer],
                        )?;
                        Ok(())
                    })
                    .await
                    .unwrap();
            }
            .boxed()
        },
    );

    let response = delete_batch(&state, &run_id).await;

    let deleted = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    assert_eq!(deleted.discussions_deleted, 1);
    assert!(deleted.kept.is_empty(), "{:?}", deleted.kept);
    assert!(!std::path::Path::new(&path).exists(), "{path} stays");
    assert!(!branch_exists(repo.path(), &branch), "{branch} stays");
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2270 — a child that leaves the batch between the delete's looks
/// refuses it under the `batch_changed` code, which names no child.
#[tokio::test]
async fn a_batch_that_changes_during_its_delete_is_refused_as_changed() {
    use futures::FutureExt;
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Staying", "Leaving the batch"], None).await;
    let run_id = run_of(&state, &children[0]).await;
    let (moving, child) = (state.clone(), children[1].clone());
    in_batch_delete(
        &run_id,
        super::crud::BatchDeletePhase::BeforeStartLocks,
        move || {
            async move {
                moving
                    .db
                    .with_conn(move |conn| {
                        conn.execute(
                            "UPDATE discussions SET workflow_run_id = NULL WHERE id = ?1",
                            [&child],
                        )?;
                        Ok(())
                    })
                    .await
                    .unwrap();
            }
            .boxed()
        },
    );

    let refused = delete_batch(&state, &run_id).await;

    assert!(!refused.success);
    assert_refused_as(&refused, "batch_changed", None);
    assert_eq!(discussion_count(&state).await, 2);
}

/// KT-2270 — a child's worktree switched to another branch keeps that branch,
/// under a code naming the discussion's own branch.
#[tokio::test]
#[serial_test::parallel]
async fn a_childs_worktree_on_another_branch_keeps_it_as_not_the_discussions() {
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Switched child"], None).await;
    dispatch(&state, &children[0]).await;
    let child = stored(&state, &children[0]).await;
    let (path, branch) = (
        child.workspace_path.expect("a worktree"),
        child.worktree_branch.expect("a branch"),
    );
    run_git(
        std::path::Path::new(&path),
        &["switch", "-q", "-c", "elsewhere"],
    );
    let run_id = run_of(&state, &children[0]).await;

    let response = delete_batch(&state, &run_id).await;

    let deleted = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    assert_eq!(deleted.kept.len(), 1, "{:?}", deleted.kept);
    let kept = &deleted.kept[0];
    assert_eq!(kept.kind, BatchDeleteKeptKind::Branch);
    assert_eq!(kept.branch.as_deref(), Some("elsewhere"));
    assert_eq!(
        kept.reason,
        BatchDeleteKeptReason::NotTheDiscussionBranch {
            expected: branch.clone()
        }
    );
    assert!(!std::path::Path::new(&path).exists(), "{path} stays");
    assert!(branch_exists(repo.path(), "elsewhere"));
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2270 — a child whose row names no branch keeps its worktree's branch,
/// under the `no_own_branch` code.
#[tokio::test]
#[serial_test::parallel]
async fn a_child_naming_no_branch_keeps_its_worktrees_branch_as_not_its_own() {
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Unnamed branch"], None).await;
    dispatch(&state, &children[0]).await;
    let child = stored(&state, &children[0]).await;
    let (path, branch) = (
        child.workspace_path.expect("a worktree"),
        child.worktree_branch.expect("a branch"),
    );
    let id = children[0].clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE discussions SET worktree_branch = NULL WHERE id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let run_id = run_of(&state, &children[0]).await;

    let response = delete_batch(&state, &run_id).await;

    let deleted = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    assert_eq!(
        deleted.kept,
        vec![BatchDeleteKept {
            kind: BatchDeleteKeptKind::Branch,
            path: None,
            branch: Some(branch.clone()),
            reason: BatchDeleteKeptReason::NoOwnBranch,
            detail: deleted.kept_branches[0].clone(),
        }]
    );
    assert!(!std::path::Path::new(&path).exists(), "{path} stays");
    assert!(branch_exists(repo.path(), &branch));
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2270 — a child's worktree written to after the delete judged it is
/// kept with its work, under the `unsaved_work` code.
#[tokio::test]
#[serial_test::parallel]
async fn a_worktree_written_to_during_a_batch_delete_is_kept_as_unsaved_work() {
    use futures::FutureExt;
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Written child"], None).await;
    dispatch(&state, &children[0]).await;
    let child = stored(&state, &children[0]).await;
    let (path, branch) = (
        child.workspace_path.expect("a worktree"),
        child.worktree_branch.expect("a branch"),
    );
    let run_id = run_of(&state, &children[0]).await;
    let unsaved = std::path::Path::new(&path).join("unsaved.txt");
    let written = unsaved.clone();
    in_batch_delete(
        &run_id,
        super::crud::BatchDeletePhase::UnderStartLocks,
        move || async move { std::fs::write(&written, "work").unwrap() }.boxed(),
    );

    let response = delete_batch(&state, &run_id).await;

    let deleted = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    assert_eq!(deleted.discussions_deleted, 1);
    assert_eq!(
        deleted.kept_worktrees.len(),
        1,
        "{:?}",
        deleted.kept_worktrees
    );
    assert!(
        deleted.kept_worktrees[0].starts_with(&format!("worktree kept at {path}: ")),
        "{:?}",
        deleted.kept_worktrees
    );
    assert_eq!(
        deleted.kept,
        vec![BatchDeleteKept {
            kind: BatchDeleteKeptKind::Worktree,
            path: Some(path.clone()),
            branch: None,
            reason: BatchDeleteKeptReason::UnsavedWork,
            detail: deleted.kept_worktrees[0].clone(),
        }]
    );
    assert!(unsaved.exists(), "the work went");
    assert!(branch_exists(repo.path(), &branch), "its branch went");
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2270 — a child's branch another discussion names stays when its
/// worktree goes, under the `branch_in_use` code.
#[tokio::test]
#[serial_test::parallel]
async fn deleting_a_batch_keeps_a_branch_another_discussion_names_as_in_use() {
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Named child"], None).await;
    let outside = isolated_batch(&state, &["Naming"], None).await.remove(0);
    dispatch(&state, &children[0]).await;
    let child = stored(&state, &children[0]).await;
    let (path, branch) = (
        child.workspace_path.expect("a worktree"),
        child.worktree_branch.expect("a branch"),
    );
    let (naming, named) = (outside.clone(), branch.clone());
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE discussions SET worktree_branch = ?2 WHERE id = ?1",
                rusqlite::params![naming, named],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let run_id = run_of(&state, &children[0]).await;

    let response = delete_batch(&state, &run_id).await;

    let deleted = response
        .data
        .unwrap_or_else(|| panic!("{:?}", response.error));
    assert_eq!(deleted.discussions_deleted, 1);
    assert!(
        deleted.kept_worktrees.is_empty(),
        "{:?}",
        deleted.kept_worktrees
    );
    assert_eq!(
        deleted.kept_branches,
        vec![format!(
            "branch kept: {branch} (the worktree of discussion {outside} names it)"
        )]
    );
    assert_eq!(
        deleted.kept,
        vec![BatchDeleteKept {
            kind: BatchDeleteKeptKind::Branch,
            path: None,
            branch: Some(branch.clone()),
            reason: BatchDeleteKeptReason::BranchInUse,
            detail: deleted.kept_branches[0].clone(),
        }]
    );
    assert!(!std::path::Path::new(&path).exists(), "{path} stays");
    assert!(branch_exists(repo.path(), &branch), "the named branch went");
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2209 — the order that leaked a map entry before the map held weak
/// handles: the waiter is dropped first, then its holder lets go. No live
/// handle is left, and the next acquire (of another discussion) sweeps the
/// entry itself out of the map.
#[tokio::test]
async fn a_waiter_dropped_before_its_holder_lets_go_leaves_no_map_entry() {
    let id = "waiter-then-holder";
    let held = crate::core::worktree::ProvisioningLock::acquire(id).await;
    let waiter = tokio::spawn(crate::core::worktree::ProvisioningLock::acquire(id));
    until(|| crate::core::worktree::provisioning_lock_users(id) == 2).await;
    waiter.abort();
    assert!(waiter.await.is_err(), "the waiter got the lock");
    drop(held);
    assert_eq!(crate::core::worktree::provisioning_lock_users(id), 0);

    drop(crate::core::worktree::ProvisioningLock::acquire("another-discussion").await);

    assert!(
        !crate::core::worktree::provisioning_lock_entry(id),
        "the dead entry stayed in the map"
    );
}

/// KT-2209 — a discussion deleted while its dispatch waited for the
/// provisioning lock makes no worktree, and the person reads that.
#[tokio::test]
async fn a_discussion_deleted_before_its_worktree_is_made_gets_none() {
    let (repo, _, feature) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Gone first"], None).await;
    let held = crate::core::worktree::ProvisioningLock::acquire(&children[0]).await;
    let (dispatching, child) = (state.clone(), children[0].clone());
    let handle = tokio::spawn(async move { dispatch(&dispatching, &child).await });
    let id = children[0].clone();
    until(|| crate::core::worktree::provisioning_lock_users(&id) == 2).await;
    let gone = children[0].clone();
    state
        .db
        .with_conn(move |conn| {
            conn.execute("DELETE FROM discussions WHERE id = ?1", [&gone])?;
            Ok(())
        })
        .await
        .unwrap();
    drop(held);

    let body = handle.await.unwrap();

    assert!(
        body.contains("deleted before its worktree was made"),
        "{body}"
    );
    assert_no_worktree_left(repo.path());
    assert_main_checkout_untouched(repo.path(), &feature);
}

/// KT-2209 — a start check that cannot read the discussion's row refuses the
/// start: no agent runs on a check that failed.
#[tokio::test]
async fn a_start_check_that_fails_refuses_the_start() {
    let (repo, _, _) = owner_checkout();
    let state = state_with_project(repo.path()).await;
    let children = isolated_batch(&state, &["Unchecked"], None).await;
    awaiting_child_without_dispatch(&state, &children[0]).await;
    super::streaming::START_CHECK_FAILS
        .lock()
        .unwrap()
        .insert(children[0].clone());

    let body = dispatch(&state, &children[0]).await;

    assert!(
        body.contains("could not be checked before its agent started"),
        "{body}"
    );
    let (awaiting, _) = awaiting_and_messages(&state, &children[0]).await;
    assert!(!awaiting, "the discussion is still marked as owed a reply");
}

/// KT-2209 — what git did decides what a rollback removes: a create made the
/// checkout and its branch, a second create of the same slug only found
/// them, and a re-attach adds the checkout of a branch it never made.
#[test]
fn creating_and_reattaching_a_worktree_say_what_they_made() {
    let (repo, _, _) = owner_checkout();
    let made =
        crate::core::worktree::create_discussion_worktree_made(repo.path(), "proj", "said", "main")
            .unwrap();
    assert!(made.added && made.branch_created);
    let found =
        crate::core::worktree::create_discussion_worktree_made(repo.path(), "proj", "said", "main")
            .unwrap();
    assert!(!found.added && !found.branch_created);
    assert!(same_dir(
        &found.info.path,
        std::path::Path::new(&made.info.path)
    ));
    let reused =
        crate::core::worktree::reattach_worktree_made(repo.path(), "proj", "said", "kronn/said")
            .unwrap();
    assert!(!reused.added && !reused.branch_created);
    crate::core::worktree::remove_discussion_worktree(repo.path(), &made.info.path, None).unwrap();
    let back =
        crate::core::worktree::reattach_worktree_made(repo.path(), "proj", "said", "kronn/said")
            .unwrap();
    assert!(back.added && !back.branch_created);
}

/// KT-2209 — the batch summaries report a child's live work, whichever way it
/// is registered, so the sidebar offers « Stop the batch » on a batch that
/// looks finished while a command still runs, and stops offering it once
/// that work ends. A batch with nothing live reports none.
#[tokio::test]
async fn the_batch_summary_reports_a_childs_live_work_while_it_runs() {
    async fn live_work_of(state: &AppState, run_id: &str) -> bool {
        let summaries = crate::api::workflows::list_batch_run_summaries(State(state.clone()))
            .await
            .0
            .data
            .expect("the summaries load");
        summaries
            .into_iter()
            .find(|summary| summary.run_id == run_id)
            .expect("the batch is listed")
            .live_work
    }
    for work in [
        LiveWork::Stream,
        LiveWork::Dispatch,
        LiveWork::Runtime,
        LiveWork::CommandJob,
    ] {
        let (repo, _, _) = owner_checkout();
        let state = state_with_project(repo.path()).await;
        let live = isolated_batch(&state, &["Running a command"], None).await;
        let quiet = isolated_batch(&state, &["Nothing running"], None).await;
        let (live_run, quiet_run) = (
            run_of(&state, &live[0]).await,
            run_of(&state, &quiet[0]).await,
        );
        assert!(
            !live_work_of(&state, &live_run).await,
            "{work:?}: live before any work"
        );

        register_live_work(&state, &live[0], work).await;

        assert!(
            live_work_of(&state, &live_run).await,
            "{work:?}: live work not reported"
        );
        assert!(
            !live_work_of(&state, &quiet_run).await,
            "{work:?}: the other batch is live"
        );
        state.cancel_registry.lock().unwrap().clear();
        state.agent_runtime_registry.lock().unwrap().clear();
        assert!(
            !live_work_of(&state, &live_run).await,
            "{work:?}: ended work still reported"
        );
    }
}
