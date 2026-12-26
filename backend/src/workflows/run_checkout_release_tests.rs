use super::*;
use crate::models::{WorkflowRun, WorkflowSafety, WorkflowTrigger};
use chrono::Utc;

const WORKFLOW: &str = "release";

fn git(cwd: &Path, args: &[&str]) -> String {
    let out = crate::core::cmd::git_cmd()
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(cwd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

struct Fixture {
    db: Database,
    _dir: tempfile::TempDir,
    repo: PathBuf,
}

async fn fixture() -> Fixture {
    let dir = tempfile::TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "test@kronn.local"]);
    git(&repo, &["config", "user.name", "test"]);
    std::fs::write(repo.join("README.md"), "test\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let db = Database::open_in_memory().unwrap();
    let now = Utc::now();
    let project: crate::models::Project = serde_json::from_value(serde_json::json!({
        "id": "proj", "name": "Release", "path": repo.to_string_lossy(),
        "repo_url": null, "token_override": null,
        "ai_config": {"detected": false, "configs": []},
        "created_at": now.to_rfc3339(), "updated_at": now.to_rfc3339(),
    }))
    .unwrap();
    let workflow = crate::models::Workflow {
        refs: Default::default(),
        retention: None,
        project_scope: None,
        pinned: false,
        id: "wf".into(),
        name: WORKFLOW.into(),
        project_id: Some(project.id.clone()),
        trigger: WorkflowTrigger::Manual,
        steps: vec![],
        actions: vec![],
        safety: WorkflowSafety {
            sandbox: false,
            max_files: None,
            max_lines: None,
            require_approval: false,
        },
        workspace_config: None,
        concurrency_limit: None,
        concurrency_key: None,
        guards: None,
        artifacts: Default::default(),
        on_failure: vec![],
        exec_allowlist: vec![],
        variables: vec![],
        enabled: true,
        created_at: now,
        updated_at: now,
    };
    db.with_conn(move |conn| {
        crate::db::projects::insert_project(conn, &project)?;
        crate::db::workflows::insert_workflow(conn, &workflow)
    })
    .await
    .unwrap();
    Fixture {
        db,
        _dir: dir,
        repo,
    }
}

impl Fixture {
    /// A run whose worktree is where the engine makes it, on its own branch.
    async fn run(&self, id: &str, status: RunStatus) -> (PathBuf, String) {
        let branch = workspace::build_branch_name(WORKFLOW, id);
        let path = self.repo.join(".kronn/worktrees").join(id);
        let shown = path.to_string_lossy().to_string();
        git(
            &self.repo,
            &["worktree", "add", "-q", "-b", &branch, &shown],
        );
        self.row(id, status, &path).await;
        (path, branch)
    }

    async fn row(&self, id: &str, status: RunStatus, path: &Path) {
        let run: WorkflowRun = serde_json::from_value(serde_json::json!({
            "id": id, "workflow_id": "wf", "status": status,
            "trigger_context": null, "step_results": [], "tokens_used": 0,
            "workspace_path": path.to_string_lossy(),
            "started_at": Utc::now().to_rfc3339(), "finished_at": null,
        }))
        .unwrap();
        self.db
            .with_conn(move |conn| crate::db::workflows::insert_run(conn, &run))
            .await
            .unwrap();
    }

    async fn release(&self, run: Option<&str>) -> Released {
        release(&self.db, "wf", run).await.unwrap()
    }

    fn has_branch(&self, branch: &str) -> bool {
        !git(&self.repo, &["branch", "--list", branch]).is_empty()
    }
}

#[tokio::test]
async fn a_clean_run_gives_back_its_folder_and_its_own_branch() {
    let fixture = fixture().await;
    let (path, branch) = fixture.run("clean-run", RunStatus::Success).await;
    let released = fixture.release(Some("clean-run")).await;
    assert_eq!(released.deletable, ["clean-run"], "{released:?}");
    assert!(!path.exists());
    assert!(!fixture.has_branch(&branch));
    assert!(!git(&fixture.repo, &["worktree", "list"]).contains("clean-run"));
}

#[tokio::test]
async fn uncommitted_work_keeps_the_run_and_says_where_it_is() {
    let fixture = fixture().await;
    let (dirty, _) = fixture.run("dirty-run", RunStatus::Failed).await;
    let (clean, _) = fixture.run("other-run", RunStatus::Success).await;
    std::fs::write(dirty.join("draft.txt"), "work").unwrap();
    let released = fixture.release(None).await;
    assert_eq!(released.deletable, ["other-run"]);
    assert_eq!(released.kept.len(), 1);
    assert_eq!(released.kept[0].run_id, "dirty-run");
    let reason = &released.kept[0].reason;
    assert!(reason.contains("1 uncommitted change"), "{reason}");
    assert!(reason.contains("dirty-run"), "{reason}");
    assert!(dirty.join("draft.txt").exists());
    assert!(!clean.exists());
}

#[tokio::test]
async fn commits_no_base_has_stay_on_their_branch() {
    let fixture = fixture().await;
    let (path, branch) = fixture.run("ahead-run", RunStatus::Success).await;
    std::fs::write(path.join("made.txt"), "made").unwrap();
    git(&path, &["add", "."]);
    git(&path, &["commit", "-q", "-m", "made by the run"]);
    let released = fixture.release(Some("ahead-run")).await;
    assert_eq!(released.deletable, ["ahead-run"], "{released:?}");
    assert_eq!(
        released.kept_branches.as_slice(),
        std::slice::from_ref(&branch)
    );
    assert!(!path.exists());
    assert!(fixture.has_branch(&branch));
}

#[tokio::test]
async fn a_detached_checkout_goes_only_when_a_ref_holds_its_commit() {
    let fixture = fixture().await;
    let (held, _) = fixture.run("held-run", RunStatus::Success).await;
    git(&held, &["checkout", "-q", "--detach", "main"]);
    let (lost, _) = fixture.run("lost-run", RunStatus::Success).await;
    git(&lost, &["checkout", "-q", "--detach", "main"]);
    git(
        &lost,
        &["commit", "-q", "--allow-empty", "-m", "on no branch"],
    );
    let released = fixture.release(None).await;
    assert_eq!(released.deletable, ["held-run"], "{released:?}");
    assert!(!held.exists());
    assert!(lost.exists());
}

#[tokio::test]
async fn a_live_or_paused_run_keeps_its_folder() {
    let fixture = fixture().await;
    let (running, _) = fixture.run("running-run", RunStatus::Running).await;
    let (paused, _) = fixture.run("paused-run", RunStatus::WaitingApproval).await;
    let released = fixture.release(None).await;
    assert!(released.deletable.is_empty(), "{released:?}");
    assert!(running.exists() && paused.exists());
}

#[tokio::test]
async fn a_folder_another_run_records_stays() {
    let fixture = fixture().await;
    let (path, _) = fixture.run("parent-run", RunStatus::Success).await;
    fixture.row("child-run", RunStatus::Success, &path).await;
    let released = fixture.release(Some("child-run")).await;
    assert_eq!(released.deletable, ["child-run"]);
    assert!(path.exists());
    // Both deleted together: nobody else records it.
    let released = fixture.release(None).await;
    assert_eq!(released.deletable.len(), 2, "{released:?}");
    assert!(!path.exists());
}

#[tokio::test]
async fn the_main_checkout_of_a_run_in_place_is_never_touched() {
    let fixture = fixture().await;
    let repo = fixture.repo.clone();
    fixture.row("in-place", RunStatus::Success, &repo).await;
    let released = fixture.release(Some("in-place")).await;
    assert_eq!(released.deletable, ["in-place"]);
    assert!(repo.join("README.md").exists());
}

#[tokio::test]
async fn the_test_checkout_goes_with_its_run_unless_it_was_changed() {
    let fixture = fixture().await;
    for id in ["tested", "edited"] {
        fixture.run(id, RunStatus::Success).await;
        let path = fixture.repo.join(".kronn/test-runs").join(id);
        let shown = path.to_string_lossy().to_string();
        git(
            &fixture.repo,
            &["worktree", "add", "-q", "--detach", &shown, "main"],
        );
    }
    let edited = fixture.repo.join(".kronn/test-runs/edited");
    std::fs::write(edited.join("fix.txt"), "tried").unwrap();
    let released = fixture.release(None).await;
    assert_eq!(released.deletable, ["tested"], "{released:?}");
    assert!(!fixture.repo.join(".kronn/test-runs/tested").exists());
    assert!(edited.join("fix.txt").exists());
}

#[tokio::test]
async fn a_finished_run_never_takes_the_folder_of_an_unfinished_one() {
    for unfinished in [RunStatus::Running, RunStatus::WaitingApproval] {
        // Whichever of the two is judged first.
        for finished_first in [true, false] {
            let fixture = fixture().await;
            let (first, second) = if finished_first {
                (RunStatus::Success, unfinished.clone())
            } else {
                (unfinished.clone(), RunStatus::Success)
            };
            let (path, _) = fixture.run("a-run", first).await;
            fixture.row("b-run", second, &path).await;
            let released = fixture.release(None).await;
            assert_eq!(released.deletable.len(), 1, "{released:?}");
            assert_eq!(released.kept.len(), 1, "{released:?}");
            assert!(path.exists(), "{unfinished:?} {finished_first}");
        }
    }
}

#[tokio::test]
async fn a_paused_run_keeps_its_test_checkout_and_so_does_a_nested_repository() {
    let fixture = fixture().await;
    for (id, status) in [
        ("paused", RunStatus::WaitingApproval),
        ("nested", RunStatus::Success),
    ] {
        fixture.run(id, status).await;
        let path = fixture.repo.join(".kronn/test-runs").join(id);
        let shown = path.to_string_lossy().to_string();
        git(
            &fixture.repo,
            &["worktree", "add", "-q", "--detach", &shown, "main"],
        );
    }
    let inner = fixture.repo.join(".kronn/test-runs/nested/.kronn/other");
    std::fs::create_dir_all(&inner).unwrap();
    git(&inner, &["init", "-q"]);
    std::fs::write(inner.join("work.txt"), "work").unwrap();
    let released = fixture.release(None).await;
    assert!(released.deletable.is_empty(), "{released:?}");
    assert!(fixture.repo.join(".kronn/test-runs/paused").exists());
    assert!(inner.join("work.txt").exists());
}

/// Another way to write the folder, or a project inside it, is still someone in it.
#[tokio::test]
async fn a_discussion_or_a_project_inside_the_folder_keeps_it() {
    for insert in [
        "INSERT INTO discussions (id, title, agent, workspace_path, created_at, updated_at)
         VALUES ('d1', 'Room', 'ClaudeCode', ?1 || '/sub/', '2026-01-01', '2026-01-01')",
        "INSERT INTO projects (id, name, path, created_at, updated_at)
         VALUES ('p1', 'Inner', ?1 || '/app', '2026-01-01', '2026-01-01')",
    ] {
        let fx = fixture().await;
        let (path, _) = fx.run("aaaaaaaa-1", RunStatus::Success).await;
        let shown = path.to_string_lossy().into_owned();
        fx.db
            .with_conn(move |conn| Ok(conn.execute(insert, [shown])?))
            .await
            .unwrap();
        fx.release(None).await;
        assert!(path.exists(), "{insert}");
    }
}
