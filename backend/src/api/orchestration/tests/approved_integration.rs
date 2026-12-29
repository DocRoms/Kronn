//! KT-1515 — an approved delivery integrates its reviewed head without a new
//! attempt; a task moved out of `in_progress` or an unverified DoD item holds
//! the integration with its cause before the target moves, and a refusal after
//! the move is told to the room.

use super::*;

/// A CLI worker commits, `main` moves, the worker merges `main` back in and
/// delivers that merge, and the principal approves it. Returns
/// `(task_ref, parent_id, exec_id, delivered_head, main_tip)`.
async fn approved_merge_of_main(
    db: &Database,
    repo: &Path,
) -> (String, String, String, String, String) {
    let (task_ref, parent_id, _child, exec_id) = attached_cli_worker(db, repo).await;
    let path = managed_worktree_path(db, &exec_id).await;
    let worktree = Path::new(&path);
    std::fs::write(worktree.join("worker.txt"), "worker\n").unwrap();
    assert!(git(worktree, &["add", "worker.txt"]).status.success());
    assert!(git(worktree, &["commit", "-m", "worker work"])
        .status
        .success());
    std::fs::write(repo.join("main.txt"), "main\n").unwrap();
    assert!(git(repo, &["add", "main.txt"]).status.success());
    assert!(git(repo, &["commit", "-m", "main moves"]).status.success());
    let merged = git(worktree, &["merge", "--no-ff", "--no-edit", "main"]);
    assert!(merged.status.success(), "{merged:?}");
    let head = git_rev(worktree, "HEAD");

    let dod_id = dod_id_for_execution(db, &exec_id).await;
    let manifest = manifest_json_with_files_for_dod(
        &head,
        serde_json::json!([
            { "path": "main.txt", "kind": "added" },
            { "path": "worker.txt", "kind": "added" }
        ]),
        &dod_id,
        true,
    );
    let delivered = deliver_worker_manifest(db, &exec_id, "ClaudeCode", "sess-a", &manifest)
        .await
        .unwrap();
    assert!(
        matches!(delivered, DeliverOutcome::Delivered { .. }),
        "{delivered:?}"
    );
    seed_cli_session(db, 102, &parent_id, "sess-b").await;
    let reviewed = decide_review(
        db,
        &exec_id,
        &review_approve(db, &exec_id).await,
        "ClaudeCode",
        "sess-b",
    )
    .await
    .unwrap();
    assert!(
        matches!(
            reviewed,
            ReviewOutcome::Reviewed {
                verdict: ReviewVerdict::Approve,
                ..
            }
        ),
        "{reviewed:?}"
    );
    let main_tip = git_rev(repo, "main");
    (task_ref, parent_id, exec_id, head, main_tip)
}

async fn set_task_status(db: &Database, task_ref: &str, status: PlanningTaskStatus) {
    let reference = task_ref.to_string();
    db.with_conn(move |conn| {
        crate::db::planning::update_task(
            conn,
            &reference,
            &crate::models::UpdatePlanningTaskRequest {
                pinned: None,
                title: None,
                description: None,
                status: Some(status),
                priority: None,
                parent_id: None,
                blocked_reason: None,
                rank: None,
                project_ids: None,
                tags: None,
                add_tags: None,
                remove_tags: None,
                add_definition_of_done: None,
                definition_of_done: None,
                links: None,
                actor: test_actor(),
            },
        )
    })
    .await
    .unwrap();
}

/// The task's status and how many executions it ever had.
async fn task_state(db: &Database, task_ref: &str) -> (PlanningTaskStatus, i64) {
    let reference = task_ref.to_string();
    db.with_conn(move |conn| {
        let task = crate::db::planning::get_task(conn, &reference)?.expect("task");
        let executions = conn.query_row(
            "SELECT COUNT(*) FROM task_executions WHERE task_id = ?1",
            [&task.summary.id],
            |row| row.get(0),
        )?;
        Ok((task.summary.status, executions))
    })
    .await
    .unwrap()
}

/// The launch of the same task a board or a principal makes meanwhile.
async fn launch_again(
    db: &Database,
    task_ref: &str,
    parent_id: &str,
) -> Result<TaskExecution, ProvisionError> {
    provision_single_task_execution(
        db,
        ProvisionInput {
            task_reference: task_ref.to_string(),
            parent_discussion_id: parent_id.to_string(),
            worker: MessageTarget::cli(AgentType::ClaudeCode, 101),
            base_rev: Some("main".into()),
            idempotency_key: Some("kt1515-second-launch".into()),
        },
    )
    .await
}

fn is_ancestor(repo: &Path, ancestor: &str, of: &str) -> bool {
    git(repo, &["merge-base", "--is-ancestor", ancestor, of])
        .status
        .success()
}

/// Tick the DoD item `sentence` of the task with its evidence (`task_update_dod`).
async fn tick_dod_item(db: &Database, task_ref: &str, sentence: &str) {
    let (reference, sentence) = (task_ref.to_string(), sentence.to_string());
    db.with_conn(move |conn| {
        let task = crate::db::planning::get_task(conn, &reference)?.context("task")?;
        let item = task
            .definition_of_done
            .iter()
            .find(|item| item.sentence == sentence)
            .context("DoD item")?;
        crate::db::planning::update_dod_item(
            conn,
            &reference,
            &item.id,
            &crate::models::UpdatePlanningDodItemRequest {
                completed: true,
                evidence: Some("checked on the candidate".into()),
                actor: test_actor(),
            },
        )?;
        Ok(())
    })
    .await
    .unwrap();
}

/// KT-1515 — an approved delivery whose head merges the moved `main` back in
/// lands as approved and closes its task; a second launch of the task during
/// the integration is refused and starts nothing.
#[tokio::test]
#[serial_test::parallel]
async fn kt1515_an_approved_merge_of_main_delivery_reaches_done() {
    let repo = init_repo();
    let db = Database::open_in_memory().unwrap();
    let (task_ref, parent_id, exec_id, head, _) = approved_merge_of_main(&db, repo.path()).await;

    let second = launch_again(&db, &task_ref, &parent_id).await;
    assert!(
        matches!(second, Err(ProvisionError::NotLaunchable(_))),
        "{second:?}"
    );

    let outcome = run_integration(&db, &exec_id).await.unwrap();
    let IntegrationOutcome::Integrated { sha } = outcome else {
        panic!("the approved head must land, got {outcome:?}");
    };
    let done = exec_of(&db, &exec_id).await;
    assert_eq!(done.status, TaskExecutionStatus::Done);
    assert_eq!(done.attempt_no, 0, "an approve starts no new attempt");
    assert_eq!(done.integrated_sha.as_deref(), Some(sha.as_str()));
    assert_eq!(git_rev(repo.path(), "main"), sha);
    assert!(
        is_ancestor(repo.path(), &head, &sha),
        "the approved head is on main"
    );
    assert_eq!(
        task_state(&db, &task_ref).await,
        (PlanningTaskStatus::Done, 1)
    );
}

/// KT-1515 — the principal moves the task back to `todo` to launch it again
/// while its approved execution integrates. The second launch is refused, the
/// integration holds before the target moves and names the cause and its fix,
/// and the resume lands the approved head once the task is back in progress.
#[tokio::test]
#[serial_test::parallel]
async fn kt1515_a_task_moved_out_of_progress_holds_the_apply_until_fixed() {
    let repo = init_repo();
    let db = Arc::new(Database::open_in_memory().unwrap());
    let (task_ref, parent_id, exec_id, head, main_tip) =
        approved_merge_of_main(&db, repo.path()).await;
    set_task_status(&db, &task_ref, PlanningTaskStatus::Todo).await;
    let second = launch_again(&db, &task_ref, &parent_id).await;
    let Err(ProvisionError::NotLaunchable(refusal)) = second else {
        panic!("a second launch must be refused, got {second:?}");
    };
    assert!(
        refusal.contains("already has an active execution"),
        "{refusal}"
    );

    let held = run_integration(&db, &exec_id).await.unwrap();
    let IntegrationOutcome::Refused { reason } = held else {
        panic!("the integration must hold with its cause, got {held:?}");
    };
    let cause = format!("task {task_ref} is `todo`, not `in_progress`");
    assert!(reason.contains(&cause), "{reason}");
    assert_eq!(
        git_rev(repo.path(), "main"),
        main_tip,
        "the target did not move"
    );
    let parked = exec_of(&db, &exec_id).await;
    assert_eq!(parked.status, TaskExecutionStatus::Blocked);
    assert_eq!(
        parked.blocked_from_status,
        Some(TaskExecutionStatus::Applying)
    );
    assert_eq!(parked.attempt_no, 0);
    let room = parent_id.clone();
    let messages = db
        .with_conn(move |conn| crate::db::discussions::list_messages(conn, &room))
        .await
        .unwrap();
    assert!(
        messages
            .iter()
            .any(|message| message.content.contains(&cause)
                && message.content.contains("task_update")),
        "the principal room is told the cause and the fix"
    );

    let Json(early) =
        resume_execution(State(recovery_test_state(&db)), Path(exec_id.clone())).await;
    assert!(!early.success, "nothing changed yet");
    let error = early.error.unwrap_or_default();
    assert!(
        error.contains(&cause) && error.contains("task_update"),
        "{error}"
    );
    assert_eq!(git_rev(repo.path(), "main"), main_tip);

    set_task_status(&db, &task_ref, PlanningTaskStatus::InProgress).await;
    let Json(resumed) =
        resume_execution(State(recovery_test_state(&db)), Path(exec_id.clone())).await;
    assert!(resumed.success, "{:?}", resumed.error);
    let done = exec_of(&db, &exec_id).await;
    assert_eq!(done.status, TaskExecutionStatus::Done);
    assert_eq!(
        done.attempt_no, 0,
        "the reviewed head landed, no new attempt"
    );
    assert!(is_ancestor(
        repo.path(),
        &head,
        &git_rev(repo.path(), "main")
    ));
    assert_eq!(
        task_state(&db, &task_ref).await,
        (PlanningTaskStatus::Done, 1)
    );
}

/// KT-1515 — the state of 30/10: Git landed the approved head, then the task
/// was found out of `in_progress`. The resume names the cause and the fix
/// instead of a bare `TaskNotCompletable`, the room is told once, and the
/// execution closes once the task is back in progress.
#[tokio::test]
#[serial_test::parallel]
async fn kt1515_a_landed_integration_names_why_its_task_cannot_complete() {
    let repo = init_repo();
    let db = Arc::new(Database::open_in_memory().unwrap());
    let (task_ref, parent_id, exec_id, head, main_tip) =
        approved_merge_of_main(&db, repo.path()).await;
    // The saga up to `Applying`: the delivered head holds `main`, so it is its
    // own candidate. Git lands it, and the process stops before the last step.
    let execution = exec_of(&db, &exec_id).await;
    let backup =
        worktree::write_backup_ref(repo.path(), &backup_slug(&execution), &main_tip).unwrap();
    for step in [
        CheckpointStep::Anchored(main_tip.clone()),
        CheckpointStep::Built(head.clone()),
        CheckpointStep::Validating,
        CheckpointStep::Armed(backup),
    ] {
        checkpoint(&db, &exec_id, step).await.unwrap();
    }
    assert!(git(repo.path(), &["merge", "--ff-only", &head])
        .status
        .success());
    set_task_status(&db, &task_ref, PlanningTaskStatus::Todo).await;

    let Json(refused) =
        resume_execution(State(recovery_test_state(&db)), Path(exec_id.clone())).await;
    assert!(!refused.success);
    let error = refused.error.unwrap_or_default();
    assert!(
        error.contains(&format!("task {task_ref} is `todo`, not `in_progress`")),
        "{error}"
    );
    assert!(
        error.contains("task_update") && error.contains("task_exec_resume"),
        "{error}"
    );
    let parked = exec_of(&db, &exec_id).await;
    assert_eq!(parked.status, TaskExecutionStatus::Interrupted);
    assert_eq!(parked.integrated_sha, None);
    let notices = refusal_notices(&db, &parent_id).await;
    assert_eq!(notices.len(), 1, "the room is told once: {notices:?}");
    assert!(
        notices[0].contains(&format!("{task_ref} is `todo`, not `in_progress`"))
            && notices[0].contains("`task_update`")
            && notices[0].contains("task_exec_resume"),
        "{}",
        notices[0]
    );
    let Json(again) =
        resume_execution(State(recovery_test_state(&db)), Path(exec_id.clone())).await;
    assert!(!again.success);
    assert_eq!(
        refusal_notices(&db, &parent_id).await.len(),
        1,
        "the same refusal is not posted twice"
    );

    set_task_status(&db, &task_ref, PlanningTaskStatus::InProgress).await;
    let Json(resumed) =
        resume_execution(State(recovery_test_state(&db)), Path(exec_id.clone())).await;
    assert!(resumed.success, "{:?}", resumed.error);
    let done = exec_of(&db, &exec_id).await;
    assert_eq!(done.status, TaskExecutionStatus::Done);
    assert_eq!(done.integrated_sha.as_deref(), Some(head.as_str()));
    assert_eq!(done.attempt_no, 0);
    assert_eq!(
        task_state(&db, &task_ref).await,
        (PlanningTaskStatus::Done, 1)
    );
}

/// KT-1515 — a DoD item added while the approved execution validates: the
/// integration holds before the target moves and names the item and its fix;
/// ticked with its evidence, the resume lands the approved head.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::parallel]
async fn kt1515_an_unverified_dod_item_holds_before_the_target_moves() {
    let repo = init_repo();
    let control = tempfile::tempdir().unwrap();
    let db = Arc::new(Database::open_in_memory().unwrap());
    let (execution, task_ref, _) = approved_execution_with_commit(
        &db,
        repo.path(),
        "kt1515-dod",
        "slow.marker",
        "dod",
        vec![gated_validation(control.path())],
    )
    .await;
    let main_tip = git_rev(repo.path(), "main");
    let job = tokio::spawn({
        let db = db.clone();
        let id = execution.id.clone();
        async move { run_integration(&db, &id).await }
    });
    wait_for_file(&control.path().join("started")).await;
    add_dod_item_by_update(&db, &execution.id, "added during the validation").await;
    std::fs::write(control.path().join("release"), "").unwrap();

    let held = job.await.unwrap();
    let Ok(IntegrationOutcome::Refused { reason }) = held else {
        panic!("the integration must hold before the target moves, got {held:?}");
    };
    assert!(reason.contains("(added during the validation)"), "{reason}");
    assert_eq!(
        git_rev(repo.path(), "main"),
        main_tip,
        "the target did not move"
    );
    let parked = exec_of(&db, &execution.id).await;
    assert_eq!(parked.status, TaskExecutionStatus::Blocked);
    assert_eq!(
        parked.blocked_from_status,
        Some(TaskExecutionStatus::Applying)
    );
    let notices = refusal_notices(&db, &execution.parent_discussion_id).await;
    assert!(
        notices
            .iter()
            .any(|notice| notice.contains("added during the validation")
                && notice.contains("task_update_dod")
                && notice.contains("task_exec_resume")),
        "{notices:?}"
    );

    tick_dod_item(&db, &task_ref, "added during the validation").await;
    let Json(resumed) =
        resume_execution(State(recovery_test_state(&db)), Path(execution.id.clone())).await;
    assert!(resumed.success, "{:?}", resumed.error);
    let done = exec_of(&db, &execution.id).await;
    assert_eq!(done.status, TaskExecutionStatus::Done);
    assert_eq!(done.attempt_no, execution.attempt_no, "no new attempt");
    assert_eq!(
        done.integrated_sha.as_deref(),
        Some(git_rev(repo.path(), "main").as_str())
    );
    assert_ne!(git_rev(repo.path(), "main"), main_tip);
    assert_eq!(
        task_state(&db, &task_ref).await,
        (PlanningTaskStatus::Done, 1)
    );
}
