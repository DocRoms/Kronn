//! KT-317 — persistence + state-machine tests (DoD-6): constraints, forbidden
//! transitions, idempotence, concurrency, saga-checkpoint resume, lineage. No
//! Git integration (that is KT-320).

use super::*;
use rusqlite::{params, Connection};

use crate::models::{
    saga_resume_action, AgentType, BlockedReasonCode, CampaignWorkerSelection,
    CancellationCleanupPolicy, ExecutionRecoveryAction, ExecutionTimeoutKind,
    LaunchSingleTaskInput, MessageTarget, MessageTargetKind, ModelTier, OrchestrationActor,
    OrchestrationControlState, OrchestrationResiliencePolicy, OrchestrationRunInput,
    OrchestrationRunKind, PlanningActorKind, SagaResumeAction, TaskExecutionStatus,
    TaskWorkerScope, ValidationSpec,
};

fn seed_session(conn: &Connection, pk: i64, agent_type: &str, session_id: &str) {
    conn.execute(
        "INSERT INTO discussion_sessions \
         (id, disc_id, agent_type, session_id, role, status, joined_at) \
         VALUES (?1, ?2, ?3, ?4, 'peer', 'active', '2026-01-01T00:00:00Z')",
        params![pk, DISC, agent_type, session_id],
    )
    .unwrap();
}

#[path = "orchestration_fixture.rs"]
mod fixture;
use fixture::{backend_actor, seed_task, setup, working_execution, DISC};

fn seed_plan_task(conn: &Connection, task_id: &str, number: i64, position: i64, placement: &str) {
    seed_task(conn, task_id, number);
    conn.execute(
        "UPDATE planning_tasks SET status = 'todo' WHERE id = ?1",
        [task_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO planning_task_projects (task_id, project_id) VALUES (?1, 'p1')",
        [task_id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO planning_task_discussions \
         (task_id, discussion_id, placement, is_primary, position, created_at) \
         VALUES (?1, ?2, ?3, 0, ?4, '2026-01-01T00:00:00Z')",
        params![task_id, DISC, placement, position],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO planning_task_dod_items \
         (id, task_id, sentence, completed, position, created_at, updated_at) \
         VALUES (?1, ?2, 'done means tested', 0, 0, \
                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        params![format!("dod-{task_id}"), task_id],
    )
    .unwrap();
}

fn campaign(
    conn: &Connection,
    concurrency: u32,
    cli_concurrency: u32,
) -> crate::models::OrchestrationRun {
    let mut input = OrchestrationRunInput::single_task(DISC);
    input.kind = OrchestrationRunKind::Campaign;
    input.project_id = Some("p1".into());
    input.target_branch = Some("main".into());
    input.max_concurrent_executions = concurrency;
    input.max_cli_concurrent_executions = cli_concurrency;
    input.allowed_agents = vec![AgentType::Codex, AgentType::ClaudeCode];
    input.default_worker = Some(CampaignWorkerSelection {
        target: MessageTarget::agent(AgentType::Codex),
        model: Some("gpt-test".into()),
        profile_id: Some("profile-test".into()),
    });
    create_orchestration_run(conn, &input).unwrap()
}

#[test]
fn task_worker_transport_contract_is_closed_over_all_three_identity_kinds() {
    for valid in [
        MessageTarget::discussion_agent(AgentType::Ollama),
        MessageTarget::discussion_agent(AgentType::LiteLlm),
        MessageTarget::discussion_agent(AgentType::Nvidia),
        MessageTarget::agent(AgentType::ClaudeCode),
        MessageTarget::agent(AgentType::Codex),
        MessageTarget::cli(AgentType::ClaudeCode, 42),
    ] {
        ensure_task_worker_transport_compatible(&valid)
            .unwrap_or_else(|error| panic!("valid target {valid:?} refused: {error}"));
    }

    for invalid in [
        MessageTarget::discussion_agent(AgentType::ClaudeCode),
        MessageTarget::discussion_agent(AgentType::Codex),
        MessageTarget::agent(AgentType::Ollama),
        MessageTarget::agent(AgentType::LiteLlm),
        MessageTarget::agent(AgentType::Nvidia),
        MessageTarget::cli(AgentType::Ollama, 42),
    ] {
        let error = ensure_task_worker_transport_compatible(&invalid)
            .expect_err("cross-transport worker target must fail closed");
        assert!(error.to_string().contains("incompatible worker transport"));
    }
}

/// Launch a fresh execution for `task_id` and drive it through `path`, asserting
/// each guarded transition is accepted. Returns the execution id.
fn launch_and_drive(
    conn: &Connection,
    task_id: &str,
    number: i64,
    path: &[TaskExecutionStatus],
) -> String {
    seed_task(conn, task_id, number);
    let id = launch_single_task(
        conn,
        &LaunchSingleTaskInput::new(task_id, DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution
    .id;
    for &to in path {
        assert!(
            transition_execution(conn, &id, to, &backend_actor(), serde_json::json!({})).unwrap(),
            "expected transition to {to:?} to be accepted"
        );
    }
    id
}

/// Independent transcription of the ADR §3 owner-table + diagram (l.199-281),
/// used to LOCK `can_transition_to`. Kept separate from the impl on purpose: if
/// either drifts, `transition_matrix_locks_all_fifteen_states` fails.
fn adr_legal(from: TaskExecutionStatus, to: TaskExecutionStatus) -> bool {
    use TaskExecutionStatus::*;
    if from == to || matches!(from, Done | Failed | Cancelled) {
        return false;
    }
    // Owner-table generalizations (l.278-281): any non-terminal may be
    // interrupted, cancelled or escalated.
    if matches!(to, Interrupted | Cancelled | Escalated) {
        return true;
    }
    // Interrupted is the universal resume point (owner-table + §3): structurally
    // it reaches ANY non-terminal target — modelled by nature here, NOT by copying
    // the diagram's partial arrow list (which strands AwaitingReview/Approved/
    // ChangesRequested/Pending). The concrete narrowing to `interrupted_from_status`
    // is a runtime guard, proven by the DB resume tests, not by this pure matrix.
    if from == Interrupted {
        return !to.is_terminal();
    }
    matches!(
        (from, to),
        (Pending, Provisioning)
            | (Provisioning, Working)
            | (Provisioning, Blocked)
            | (Provisioning, Failed)
            // KT-862: the principal takes back an integration send-back whose failure
            // did not come from the delivery. Guarded in the transition primitive.
            | (Provisioning, Approved)
            | (Blocked, Provisioning)
            | (Blocked, Applying)
            | (Working, AwaitingReview)
            | (Working, Approved)
            | (AwaitingReview, Approved)
            | (AwaitingReview, ChangesRequested)
            | (Approved, Integrating)
            | (ChangesRequested, Working)
            // KT-319 tranche 3b: request_changes re-enters the provisioning handshake so a CLI
            // worker re-accepts a control offer before working the next attempt.
            | (ChangesRequested, Provisioning)
            | (Integrating, Validating)
            | (Integrating, ChangesRequested)
            | (Validating, Applying)
            | (Validating, ChangesRequested)
            | (Applying, Done)
            | (Applying, Integrating)
            | (Applying, Blocked)
            | (Escalated, Approved)
            | (Escalated, Working)
    )
}

fn table_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
        params![name],
        |r| r.get(0),
    )
    .unwrap()
}

fn index_exists(conn: &Connection, name: &str) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='index' AND name=?1)",
        params![name],
        |r| r.get(0),
    )
    .unwrap()
}

#[test]
fn migration_creates_tables_indexes_and_lineage_columns() {
    let conn = setup();
    assert!(table_exists(&conn, "orchestration_runs"));
    assert!(table_exists(&conn, "task_executions"));
    assert!(table_exists(&conn, "task_execution_events"));
    assert!(table_exists(&conn, "task_execution_validation_runs"));
    assert!(index_exists(
        &conn,
        "idx_task_executions_one_active_per_task"
    ));
    assert!(index_exists(&conn, "idx_task_executions_idempotency"));
    assert!(table_exists(&conn, "orchestration_run_events"));
    assert!(index_exists(&conn, "idx_task_executions_cli_active"));
    assert!(table_exists(&conn, "task_execution_recovery"));
    assert!(table_exists(&conn, "task_execution_assignment_events"));
    assert!(table_exists(&conn, "orchestration_reconciliation_events"));
    assert!(table_exists(&conn, "orchestration_run_resilience_policy"));

    for table in ["planning_task_events", "task_execution_events"] {
        let present: bool = conn
            .query_row(
                &format!(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('{table}') WHERE name='actor_session_id')"
                ),
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(present, "missing durable actor session on {table}");
    }

    // Lineage columns landed on discussion_workspaces.
    for col in ["parent_discussion_id", "base_sha", "task_execution_id"] {
        let present: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('discussion_workspaces') WHERE name=?1)",
                params![col],
                |r| r.get(0),
            )
            .unwrap();
        assert!(present, "missing lineage column {col}");
    }
}

#[test]
fn completed_native_dispatch_without_delivery_interrupts_the_working_execution() {
    let conn = setup();
    let exec_id = launch_and_drive(
        &conn,
        "t-undelivered",
        1099,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
        ],
    );
    conn.execute(
        "INSERT INTO messages
         (id, discussion_id, role, content, timestamp, sort_order, received_at)
         VALUES ('message-undelivered', ?1, 'User', 'go', ?2, 1, ?2)",
        params![DISC, chrono::Utc::now().to_rfc3339()],
    )
    .unwrap();
    crate::db::agent_dispatch::enqueue_for_latest_user(
        &conn,
        crate::db::agent_dispatch::NewLatestUserDispatch {
            id: "dispatch-undelivered",
            discussion_id: DISC,
            dedupe_key: "message:message-undelivered",
            agent_override: None,
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )
    .unwrap();
    attach_execution_dispatch(&conn, &exec_id, "dispatch-undelivered").unwrap();

    let interrupted = interrupt_undelivered_execution_for_dispatch(
        &conn,
        "dispatch-undelivered",
        "worker_completed_without_delivery",
        &backend_actor(),
    )
    .unwrap()
    .expect("a terminal worker without a manifest must be checkpointed");
    assert_eq!(interrupted.execution_id, exec_id);
    assert_eq!(interrupted.parent_discussion_id, DISC);
    assert_eq!(interrupted.task_id, "t-undelivered");

    let execution = get_task_execution(&conn, &exec_id).unwrap().unwrap();
    assert_eq!(execution.status, TaskExecutionStatus::Interrupted);
    assert_eq!(
        execution.interrupted_from_status,
        Some(TaskExecutionStatus::Working)
    );
    let recovery = get_execution_recovery(&conn, &exec_id).unwrap().unwrap();
    assert_eq!(
        recovery.recovery_action,
        crate::models::ExecutionRecoveryAction::ResumeWorker
    );
    assert_eq!(
        recovery.recovery_reason,
        "worker_completed_without_delivery"
    );
    // KT-1540 — the parked decision waits to be applied once; it is not consumed.
    assert!(recovery.pending);

    let events = list_execution_events(&conn, &exec_id).unwrap();
    let interruption = events
        .iter()
        .find(|event| event.to_status == Some(TaskExecutionStatus::Interrupted))
        .expect("the interruption must be journaled");
    assert_eq!(
        interruption.changes["reason"],
        "worker_completed_without_delivery"
    );

    assert!(
        interrupt_undelivered_execution_for_dispatch(
            &conn,
            "dispatch-undelivered",
            "worker_completed_without_delivery",
            &backend_actor(),
        )
        .unwrap()
        .is_none(),
        "settlement replay must not duplicate the interruption"
    );
}

/// KT-1782 — a stopped worker is parked under the same rule as one that ended
/// by itself: its consumed resume is armed again like theirs.
#[test]
fn a_stopped_worker_reason_is_an_undelivered_worker_reason() {
    assert!(is_undelivered_worker_reason(
        "worker_stopped_without_delivery"
    ));
    assert!(is_undelivered_worker_reason(
        "worker_stopped_without_delivery: last task_exec_deliver was refused: no manifest"
    ));
    assert!(is_undelivered_worker_reason(
        "worker_completed_without_delivery"
    ));
    assert!(is_undelivered_worker_reason(
        "worker_failed_without_delivery"
    ));
    assert!(!is_undelivered_worker_reason("worker_stopped"));
    assert!(!is_undelivered_worker_reason("quota_exhausted:Codex"));

    let conn = setup();
    let exec_id = launch_and_drive(
        &conn,
        "t-stopped",
        1098,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
        ],
    );
    conn.execute(
        "INSERT INTO messages
         (id, discussion_id, role, content, timestamp, sort_order, received_at)
         VALUES ('message-stopped', ?1, 'User', 'go', ?2, 1, ?2)",
        params![DISC, chrono::Utc::now().to_rfc3339()],
    )
    .unwrap();
    crate::db::agent_dispatch::enqueue_for_latest_user(
        &conn,
        crate::db::agent_dispatch::NewLatestUserDispatch {
            id: "dispatch-stopped",
            discussion_id: DISC,
            dedupe_key: "message:message-stopped",
            agent_override: None,
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )
    .unwrap();
    attach_execution_dispatch(&conn, &exec_id, "dispatch-stopped").unwrap();
    interrupt_undelivered_execution_for_dispatch(
        &conn,
        "dispatch-stopped",
        "worker_stopped_without_delivery",
        &backend_actor(),
    )
    .unwrap()
    .expect("a stopped worker without a delivery must be checkpointed");
    let parked = get_execution_recovery(&conn, &exec_id).unwrap().unwrap();
    assert_eq!(parked.recovery_reason, "worker_stopped_without_delivery");
    assert!(parked.pending);

    clear_execution_recovery(&conn, &exec_id, "resume_worker").unwrap();
    assert!(
        rearm_consumed_recovery(&conn, &exec_id).unwrap(),
        "the consumed resume of a stopped worker is armed again as is"
    );
    assert!(
        get_execution_recovery(&conn, &exec_id)
            .unwrap()
            .unwrap()
            .pending
    );
}

/// KT-2037 — a worker stopped at the run time limit is parked under the same
/// rule as the other undelivered ends: its consumed resume is armed again.
#[test]
fn a_timed_out_worker_reason_is_an_undelivered_worker_reason() {
    assert_eq!(WORKER_TIMED_OUT_REASON, "worker_timed_out_without_delivery");
    assert!(is_undelivered_worker_reason(WORKER_TIMED_OUT_REASON));
    assert!(is_undelivered_worker_reason(
        "worker_timed_out_without_delivery: last task_exec_deliver was refused: no manifest"
    ));
    assert!(!is_undelivered_worker_reason("worker_timed_out"));
    // KT-2118 — so is a worker whose dead dispatch the watchdog escalated.
    assert!(is_undelivered_worker_reason(WORKER_STALLED_REASON));
    assert!(is_undelivered_worker_reason(
        WORKER_STALLED_PROCESSES_LEFT_REASON
    ));

    let conn = setup();
    let exec_id = launch_and_drive(
        &conn,
        "t-timed-out",
        2037,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
        ],
    );
    conn.execute(
        "INSERT INTO messages
         (id, discussion_id, role, content, timestamp, sort_order, received_at)
         VALUES ('message-timed-out', ?1, 'User', 'go', ?2, 1, ?2)",
        params![DISC, chrono::Utc::now().to_rfc3339()],
    )
    .unwrap();
    crate::db::agent_dispatch::enqueue_for_latest_user(
        &conn,
        crate::db::agent_dispatch::NewLatestUserDispatch {
            id: "dispatch-timed-out",
            discussion_id: DISC,
            dedupe_key: "message:message-timed-out",
            agent_override: None,
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )
    .unwrap();
    attach_execution_dispatch(&conn, &exec_id, "dispatch-timed-out").unwrap();
    interrupt_undelivered_execution_for_dispatch(
        &conn,
        "dispatch-timed-out",
        WORKER_TIMED_OUT_REASON,
        &backend_actor(),
    )
    .unwrap()
    .expect("a worker stopped at the limit must be checkpointed");
    let parked = get_execution_recovery(&conn, &exec_id).unwrap().unwrap();
    assert_eq!(parked.recovery_reason, WORKER_TIMED_OUT_REASON);
    assert!(parked.pending);

    clear_execution_recovery(&conn, &exec_id, "resume_worker").unwrap();
    assert!(
        rearm_consumed_recovery(&conn, &exec_id).unwrap(),
        "the consumed resume of a timed-out worker is armed again as is"
    );
}

#[test]
fn a_follow_up_turn_in_a_worker_room_is_not_a_worker_launch() {
    // Why the worker-scope guard was wrong: it asked whether the ROOM hosts a
    // worker, then refused every turn taken in it. Open the child room of a
    // delegated task, ask the worker a follow-up or mention a second agent to
    // review its work, and the message was stored and then refused — the room
    // was write-only from the launch onwards.
    //
    // The two dispatches are indistinguishable by room and perfectly
    // distinguishable by dispatch, which is the whole correction.
    let conn = setup();
    let exec_id = launch_and_drive(
        &conn,
        "t-follow-up",
        1101,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
        ],
    );
    let enqueue = |message_id: &str, dispatch_id: &str| {
        conn.execute(
            "INSERT INTO messages
             (id, discussion_id, role, content, timestamp, sort_order, received_at)
             VALUES (?1, ?2, 'User', 'go', ?3,
                     (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM messages WHERE discussion_id = ?2), ?3)",
            params![message_id, DISC, chrono::Utc::now().to_rfc3339()],
        )
        .unwrap();
        crate::db::agent_dispatch::enqueue_for_latest_user(
            &conn,
            crate::db::agent_dispatch::NewLatestUserDispatch {
                id: dispatch_id,
                discussion_id: DISC,
                dedupe_key: &format!("message:{message_id}"),
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
    };

    enqueue("m-launch", "dispatch-launch");
    attach_execution_dispatch(&conn, &exec_id, "dispatch-launch").unwrap();
    // A human writes in the same room afterwards.
    enqueue("m-follow-up", "dispatch-follow-up");

    assert!(
        crate::db::orchestration::get_execution_for_dispatch(&conn, "dispatch-launch")
            .unwrap()
            .is_some(),
        "the launch carries its execution, and keeps its delivery capability"
    );
    assert!(
        crate::db::orchestration::get_execution_for_dispatch(&conn, "dispatch-follow-up")
            .unwrap()
            .is_none(),
        "the follow-up has no execution: it is an ordinary turn, not a launch \
         missing its lineage, and must run as one"
    );
}

#[test]
fn http_turn_telemetry_replaces_same_dispatch_and_preserves_rework() {
    let conn = setup();
    let exec_id = launch_and_drive(
        &conn,
        "t-http-telemetry",
        1100,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
        ],
    );
    let enqueue = |message_id: &str, dispatch_id: &str| {
        conn.execute(
            "INSERT INTO messages
             (id, discussion_id, role, content, timestamp, sort_order, received_at)
             VALUES (?1, ?2, 'User', 'go', ?3,
                     (SELECT COALESCE(MAX(sort_order), 0) + 1 FROM messages WHERE discussion_id = ?2), ?3)",
            params![message_id, DISC, chrono::Utc::now().to_rfc3339()],
        )
        .unwrap();
        crate::db::agent_dispatch::enqueue_for_latest_user(
            &conn,
            crate::db::agent_dispatch::NewLatestUserDispatch {
                id: dispatch_id,
                discussion_id: DISC,
                dedupe_key: &format!("message:{message_id}"),
                agent_override: None,
                chain_prompt_ids: &[],
                batch_item: None,
                group_id: None,
                group_concurrency_limit: None,
            },
        )
        .unwrap();
        attach_execution_dispatch(&conn, &exec_id, dispatch_id).unwrap();
    };
    let turn = |prompt_tokens| crate::models::TaskExecutionHttpTurnUsage {
        turn: 1,
        dispatch_id: None,
        provider: "ollama".into(),
        phase: crate::models::TaskExecutionHttpPhase::Read,
        prompt_tokens,
        cached_prompt_tokens: None,
        cache_write_prompt_tokens: None,
        eval_tokens: 10,
        duration_ms: 1_000,
        provider_ok: true,
        requested_tools: vec!["read_file".into()],
        executed_tools: vec![crate::models::TaskExecutionHttpToolUsage {
            name: "read_file".into(),
            ok: true,
        }],
    };

    enqueue("message-http-1", "dispatch-http-1");
    record_http_turn_telemetry_for_dispatch(&conn, "dispatch-http-1", &[turn(100)]).unwrap();
    record_http_turn_telemetry_for_dispatch(&conn, "dispatch-http-1", &[turn(200)]).unwrap();
    let first = list_execution_events(&conn, &exec_id)
        .unwrap()
        .into_iter()
        .filter(|event| event.action == "http_turn_telemetry")
        .collect::<Vec<_>>();
    assert_eq!(first.len(), 1, "same dispatch must be idempotent");
    assert_eq!(first[0].changes["turns"][0]["prompt_tokens"], 200);

    enqueue("message-http-2", "dispatch-http-2");
    record_http_turn_telemetry_for_dispatch(&conn, "dispatch-http-2", &[turn(300)]).unwrap();
    let sessions = list_execution_events(&conn, &exec_id)
        .unwrap()
        .into_iter()
        .filter(|event| event.action == "http_turn_telemetry")
        .filter_map(|event| event.actor_session_id)
        .collect::<Vec<_>>();
    assert_eq!(sessions, vec!["dispatch-http-1", "dispatch-http-2"]);
}

#[test]
fn recovery_decision_keeps_four_independent_clocks_and_is_consumable_once() {
    let conn = setup();
    seed_plan_task(&conn, "t-recovery", 1100, 0, "active");
    let mut input = OrchestrationRunInput::single_task(DISC);
    input.kind = crate::models::OrchestrationRunKind::Campaign;
    input.timeout_secs = Some(600);
    let run = create_orchestration_run(&conn, &input).unwrap();
    set_resilience_policy(
        &conn,
        &run.id,
        &OrchestrationResiliencePolicy {
            activity_timeout_secs: Some(30),
            review_timeout_secs: Some(120),
            human_wait_timeout_secs: Some(300),
            cancellation_cleanup_policy: CancellationCleanupPolicy::RemoveIfClean,
        },
    )
    .unwrap();
    let execution = launch_task_in_run(
        &conn,
        &run.id,
        &LaunchSingleTaskInput::new("t-recovery", DISC),
        &CampaignWorkerSelection {
            target: MessageTarget::agent(AgentType::Codex),
            model: Some("gpt-recovery".into()),
            profile_id: None,
        },
        &backend_actor(),
    )
    .unwrap()
    .execution;
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::AwaitingReview,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    reconcile_stale_task_executions(&conn).unwrap();
    let interrupted = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    let recovery = set_execution_recovery(
        &conn,
        &interrupted,
        &run,
        ExecutionRecoveryAction::AwaitReview,
        "durable delivery awaits review",
    )
    .unwrap();
    assert!(recovery.pending);
    assert!(recovery.total_deadline_at.is_some());
    assert!(recovery.activity_deadline_at.is_some());
    assert!(recovery.review_deadline_at.is_some());
    assert!(recovery.human_wait_started_at.is_none());
    assert!(list_interrupted_execution_ids(&conn)
        .unwrap()
        .contains(&execution.id));

    clear_execution_recovery(&conn, &execution.id, "await_review").unwrap();
    let consumed = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap();
    assert!(!consumed.pending);
    assert_eq!(consumed.assignment_generation, 0);
    assert!(consumed.total_deadline_at.is_some());
    assert!(consumed.activity_deadline_at.is_some());
    assert!(consumed.review_deadline_at.is_some());
}

#[test]
fn interrupted_integration_may_rebuild_after_validation_or_apply_drift() {
    use TaskExecutionStatus::*;
    assert!(TaskExecutionStatus::interrupted_resume_allowed(
        Validating,
        Integrating
    ));
    assert!(TaskExecutionStatus::interrupted_resume_allowed(
        Applying,
        Integrating
    ));
    assert!(!TaskExecutionStatus::interrupted_resume_allowed(
        Working,
        Integrating
    ));
}

#[test]
fn cancellation_cascades_dispatch_and_leaves_the_plan_task_status_to_the_principal() {
    let conn = setup();
    seed_plan_task(&conn, "t-cancel-tree", 1101, 0, "active");
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-cancel-tree", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    conn.execute(
        "UPDATE planning_tasks SET status = 'in_progress' WHERE id = 't-cancel-tree'",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) \
         VALUES ('disc-cancel-child', 'child', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) \
         VALUES ('msg-cancel', 'disc-cancel-child', 'User', 'work', \
                 '2026-01-01T00:00:00Z', 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id, \
             trigger_sort_order, dedupe_key, chain_prompt_ids_json, status, available_at, \
             created_at, updated_at) VALUES ('dispatch-cancel', 'disc-cancel-child', \
             'msg-cancel', 1, 'cancel-dedupe', '[]', 'Running', \
             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions SET sub_discussion_id = 'disc-cancel-child', \
                dispatch_job_id = 'dispatch-cancel' WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();

    let cancelled = cancel_execution_tree(
        &conn,
        &execution.id,
        "principal stopped the task",
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(cancelled.status, TaskExecutionStatus::Cancelled);
    let dispatch: String = conn
        .query_row(
            "SELECT status FROM agent_dispatch_jobs WHERE id = 'dispatch-cancel'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(dispatch, "Cancelled");
    let task: String = conn
        .query_row(
            "SELECT status FROM planning_tasks WHERE id = 't-cancel-tree'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(task, "in_progress");
}

#[test]
fn reassignment_preserves_git_and_records_provider_separately_from_identity() {
    let conn = setup();
    seed_task(&conn, "t-reassign", 1102);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-reassign", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions SET candidate_target_sha = 'target-sha', \
                candidate_merge_sha = 'merge-sha', integrated_sha = NULL, \
                worker_served_model = 'previous-worker-model' WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();
    let selection = CampaignWorkerSelection {
        target: MessageTarget::agent(AgentType::ClaudeCode).with_tier(ModelTier::Reasoning),
        model: Some("claude-reasoning".into()),
        profile_id: Some("profile-reviewer".into()),
    };
    let reassigned = reassign_execution_worker(
        &conn,
        &execution.id,
        &selection,
        "provider unavailable",
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        reassigned.candidate_target_sha.as_deref(),
        Some("target-sha")
    );
    assert_eq!(reassigned.candidate_merge_sha.as_deref(), Some("merge-sha"));
    assert_eq!(
        reassigned.worker_target_kind,
        Some(MessageTargetKind::Agent)
    );
    assert_eq!(reassigned.worker_agent_type.as_deref(), Some("ClaudeCode"));
    assert_eq!(reassigned.worker_model.as_deref(), Some("claude-reasoning"));
    assert_eq!(
        get_worker_served_model(&conn, &execution.id).unwrap(),
        None,
        "the new worker has served nothing yet"
    );
    let (provider, identity, generation): (String, String, i64) = conn
        .query_row(
            "SELECT worker_agent_type, worker_target_kind, generation \
             FROM task_execution_assignment_events WHERE task_execution_id = ?1",
            [&execution.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(provider, "ClaudeCode");
    assert_eq!(identity, "agent");
    assert_eq!(generation, 1);
}

#[test]
fn explicit_reassignment_accepts_an_escalated_worker_without_mutating_its_evidence() {
    let conn = setup();
    seed_task(&conn, "t-reassign-escalated", 1105);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-reassign-escalated", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    for status in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
        TaskExecutionStatus::Escalated,
    ] {
        transition_execution(
            &conn,
            &execution.id,
            status,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
    }
    conn.execute(
        "UPDATE task_executions SET candidate_target_sha = 'target-sha', \
                candidate_merge_sha = 'merge-sha' WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();

    let reassigned = reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::Ollama),
            model: Some("qwen3.6:35b-mlx".into()),
            profile_id: Some("profile-local-worker".into()),
        },
        "explicit fallback after a deterministic worker failure",
        &backend_actor(),
    )
    .unwrap();

    assert_eq!(reassigned.status, TaskExecutionStatus::Escalated);
    assert_eq!(
        reassigned.candidate_target_sha.as_deref(),
        Some("target-sha")
    );
    assert_eq!(reassigned.candidate_merge_sha.as_deref(), Some("merge-sha"));
    assert_eq!(reassigned.worker_agent_type.as_deref(), Some("Ollama"));
    assert_eq!(reassigned.worker_model.as_deref(), Some("qwen3.6:35b-mlx"));
    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .expect("the explicit reassignment arms exactly one new generation");
    assert_eq!(recovery.assignment_generation, 1);
    assert!(recovery.pending);
}

#[test]
fn escalated_infrastructure_checkpoint_refuses_reassignment_without_any_mutation() {
    let conn = setup();
    seed_task(&conn, "t-reassign-infra-escalated", 1106);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-reassign-infra-escalated", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    for status in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
        TaskExecutionStatus::Escalated,
    ] {
        transition_execution(
            &conn,
            &execution.id,
            status,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
    }
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "UPDATE task_execution_recovery SET recovery_action = 'block_missing_workspace', \
             recovery_reason = 'workspace missing', last_activity_at = ?2, \
             assignment_generation = 7, pending = 0, updated_at = ?2 \
         WHERE task_execution_id = ?1",
        params![execution.id, now],
    )
    .unwrap();
    let events_before = list_execution_events(&conn, &execution.id).unwrap().len();

    let error = reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::Ollama),
            model: Some("qwen3.6:35b-mlx".into()),
            profile_id: None,
        },
        "a new worker cannot restore a missing workspace",
        &backend_actor(),
    )
    .expect_err("an infrastructure checkpoint must be repaired first");
    assert!(error.to_string().contains("block_missing_workspace"));

    let unchanged = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(unchanged.status, TaskExecutionStatus::Escalated);
    assert_eq!(unchanged.worker_agent_type, execution.worker_agent_type);
    assert_eq!(unchanged.worker_model, execution.worker_model);
    assert_eq!(unchanged.dispatch_job_id, execution.dispatch_job_id);
    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .expect("the infrastructure checkpoint remains authoritative");
    assert_eq!(
        recovery.recovery_action,
        ExecutionRecoveryAction::BlockMissingWorkspace
    );
    assert_eq!(recovery.assignment_generation, 7);
    assert!(!recovery.pending);
    assert_eq!(
        list_execution_events(&conn, &execution.id).unwrap().len(),
        events_before
    );
    let assignment_events: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_execution_assignment_events \
             WHERE task_execution_id = ?1",
            [&execution.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(assignment_events, 0);
}

#[test]
fn reassignment_refuses_cross_transport_identity_before_any_durable_mutation() {
    let conn = setup();
    seed_task(&conn, "t-reassign-transport", 1104);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-reassign-transport", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    let recovery_before = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .expect("working execution has a recovery projection");

    let error = reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::ClaudeCode),
            model: None,
            profile_id: None,
        },
        "bad fallback",
        &backend_actor(),
    )
    .expect_err("a host CLI disguised as discussion_agent must be refused");
    assert!(error
        .to_string()
        .contains("host CLI providers must use kind=agent"));

    let unchanged = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(unchanged.status, TaskExecutionStatus::Working);
    assert_eq!(unchanged.worker_target_kind, None);
    assert_eq!(unchanged.dispatch_job_id, None);
    let recovery_after = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .expect("refusal keeps the existing recovery projection");
    assert_eq!(
        recovery_after.assignment_generation,
        recovery_before.assignment_generation
    );
    assert_eq!(recovery_after.pending, recovery_before.pending);
    assert_eq!(
        recovery_after.recovery_action,
        recovery_before.recovery_action
    );
    assert_eq!(
        recovery_after.recovery_reason,
        recovery_before.recovery_reason
    );
    let assignment_events: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_execution_assignment_events \
             WHERE task_execution_id = ?1",
            [&execution.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(assignment_events, 0, "refusal cannot arm a watchdog retry");
}

#[test]
fn reassignment_repairs_an_unadvanced_request_changes_attempt() {
    let conn = setup();
    seed_task(&conn, "t-reassign-rework", 1103);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-reassign-rework", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    for status in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
    ] {
        transition_execution(
            &conn,
            &execution.id,
            status,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
    }
    crate::db::worker_reviews::upsert_review(
        &conn,
        &execution.id,
        0,
        "request_changes",
        r#"{"version":"1","decision":"request_changes"}"#,
    )
    .unwrap();

    let reassigned = reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::Ollama),
            model: None,
            profile_id: None,
        },
        "recover historical native rework",
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(reassigned.attempt_no, 1);
    assert!(
        crate::db::worker_reviews::get_review(&conn, &execution.id, 1)
            .unwrap()
            .is_none()
    );
    let events = list_execution_events(&conn, &execution.id).unwrap();
    let repair = events
        .iter()
        .find(|event| event.action == "rework_attempt_repaired")
        .expect("the repair is auditable");
    assert_eq!(repair.changes["from_attempt"], 0);
    assert_eq!(repair.changes["to_attempt"], 1);
}

#[test]
fn reassignment_repairs_an_unadvanced_approved_attempt_after_validation_sendback() {
    let conn = setup();
    seed_task(&conn, "t-reassign-approved-rework", 1104);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-reassign-approved-rework", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    for status in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
    ] {
        transition_execution(
            &conn,
            &execution.id,
            status,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
    }
    crate::db::worker_reviews::upsert_review(
        &conn,
        &execution.id,
        0,
        "approve",
        r#"{"version":"1","decision":"approve"}"#,
    )
    .unwrap();

    let reassigned = reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::Ollama),
            model: None,
            profile_id: None,
        },
        "recover validation sendback",
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(reassigned.attempt_no, 1);
    assert!(
        crate::db::worker_reviews::get_review(&conn, &execution.id, 1)
            .unwrap()
            .is_none()
    );
    let events = list_execution_events(&conn, &execution.id).unwrap();
    let repair = events
        .iter()
        .find(|event| event.action == "rework_attempt_repaired")
        .expect("the approve-path repair is auditable");
    assert_eq!(repair.changes["from_attempt"], 0);
    assert_eq!(repair.changes["to_attempt"], 1);
    assert_eq!(
        repair.changes["reason"],
        "reviewed_attempt_was_not_advanced"
    );
}

/// KT-640: a principal may redirect the ONE `Blocked` hold that is a live CLI
/// control offer awaiting the exact target session's acceptance — the worker
/// never started, so the same execution/checkout/history/attempts/budget carry
/// over untouched, and the stale offer can never be usurped by a late accept.
#[test]
fn reassignment_resumes_a_blocked_awaiting_cli_acceptance_execution_and_invalidates_the_stale_offer(
) {
    let conn = setup();
    seed_task(&conn, "t-reassign-blocked-cli", 1108);
    seed_session(&conn, 91, "Codex", "cli-91");
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) \
         VALUES ('disc-blocked-child', 'child', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    let mut input = LaunchSingleTaskInput::new("t-reassign-blocked-cli", DISC);
    input.worker_target_kind = Some(MessageTargetKind::Cli);
    input.worker_cli_session_id = Some(91);
    input.worker_agent_type = Some("Codex".into());
    let execution = launch_single_task(&conn, &input, &backend_actor())
        .unwrap()
        .execution;
    set_execution_sub_discussion(&conn, &execution.id, "disc-blocked-child").unwrap();
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    let offer = match crate::db::worker_offers::open_worker_offer(
        &conn,
        &crate::db::worker_offers::NewWorkerOffer {
            id: None,
            task_execution_id: &execution.id,
            attempt_no: 0,
            target_cli_session_id: 91,
            origin_discussion_id: DISC,
            child_discussion_id: "disc-blocked-child",
            expires_at: None,
            offer_message_id: None,
            reason: None,
        },
    )
    .unwrap()
    {
        crate::db::worker_offers::OpenOutcome::Opened(offer) => offer,
        other => panic!("expected the offer to open, got {other:?}"),
    };
    block_execution(
        &conn,
        &execution.id,
        &backend_actor(),
        "waiting for the exact CLI",
        Some(BlockedReasonCode::AwaitingWorkerAcceptance),
    )
    .unwrap();

    let reassigned = reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::Ollama),
            model: Some("qwen3.6:35b-mlx".into()),
            profile_id: None,
        },
        "native handoff after the CLI never accepted",
        &backend_actor(),
    )
    .unwrap();

    // The awaiting-acceptance hold clears back to its Provisioning origin
    // (ADR §3 checkpoint guard); a native worker drives Provisioning forward
    // from there — not this db-layer primitive.
    assert_eq!(reassigned.status, TaskExecutionStatus::Provisioning);
    assert_eq!(reassigned.blocked_from_status, None);
    assert_eq!(reassigned.blocked_reason, None);
    assert_eq!(reassigned.blocked_reason_code, None);
    assert_eq!(
        reassigned.worker_target_kind,
        Some(MessageTargetKind::DiscussionAgent)
    );
    assert_eq!(reassigned.worker_agent_type.as_deref(), Some("Ollama"));
    assert_eq!(reassigned.worker_cli_session_id, None);
    // Same execution/checkout: sub_discussion_id, attempt_no and the run
    // identity carry over untouched.
    assert_eq!(
        reassigned.sub_discussion_id.as_deref(),
        Some("disc-blocked-child")
    );
    assert_eq!(reassigned.attempt_no, 0);

    let offer_status: String = conn
        .query_row(
            "SELECT status FROM task_execution_worker_offers WHERE id = ?1",
            [&offer.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(offer_status, "cancelled");
    // The superseded CLI still holds a live joined session, yet its stale
    // offer can no longer be accepted — no usurped acceptance.
    let late_accept = crate::db::worker_offers::accept_worker_offer(
        &conn, &offer.id, "Codex", "cli-91", "cli-91",
    )
    .unwrap();
    assert!(matches!(
        late_accept,
        crate::db::worker_offers::AcceptOutcome::NotAcceptable {
            status: crate::models::WorkerOfferStatus::Cancelled
        }
    ));

    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .expect("the explicit reassignment arms exactly one new generation");
    assert_eq!(recovery.assignment_generation, 1);
    assert!(recovery.pending);

    // Race: a second reassignment against the SAME once-Blocked row must not
    // silently double-apply — the CAS already cleared it to `Provisioning`,
    // which is not (by itself) a resumable worker state.
    let raced = reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::agent(AgentType::ClaudeCode),
            model: None,
            profile_id: None,
        },
        "a second, raced reassignment attempt",
        &backend_actor(),
    )
    .expect_err("the hold already resumed once; it cannot resume a second time");
    assert!(raced.to_string().contains("not a resumable worker state"));
    assert_eq!(
        get_execution_recovery(&conn, &execution.id)
            .unwrap()
            .expect("recovery row is untouched by the refused race")
            .assignment_generation,
        1
    );
}

/// The OTHER `Blocked` reason (a live CLI session already committed elsewhere)
/// still needs a human pick between a re-offer and a native worker — KT-640
/// does not widen the resumable set beyond `awaiting_worker_acceptance`.
#[test]
fn reassignment_refuses_a_blocked_session_conflict_hold_without_mutation() {
    let conn = setup();
    seed_task(&conn, "t-reassign-blocked-conflict", 1109);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-reassign-blocked-conflict", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    block_execution(
        &conn,
        &execution.id,
        &backend_actor(),
        "worker session already committed to execution other-exec (attempt 0)",
        Some(BlockedReasonCode::WorkerSessionCommittedElsewhere),
    )
    .unwrap();

    let error = reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::Ollama),
            model: None,
            profile_id: None,
        },
        "cannot self-serve a session conflict",
        &backend_actor(),
    )
    .expect_err("a session-conflict hold still needs a human pick");
    assert!(error.to_string().contains("not a resumable worker state"));

    let unchanged = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(unchanged.status, TaskExecutionStatus::Blocked);
    assert_eq!(
        unchanged.blocked_from_status,
        Some(TaskExecutionStatus::Provisioning)
    );
    assert_eq!(
        unchanged.blocked_reason_code,
        Some(BlockedReasonCode::WorkerSessionCommittedElsewhere)
    );
    let assignment_events: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_execution_assignment_events \
             WHERE task_execution_id = ?1",
            [&execution.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(assignment_events, 0, "refusal cannot arm a watchdog retry");
}

/// An `Applying`-origin `Blocked` hold (infra/dirty-main) stays refused: KT-640
/// only frees the CLI-acceptance handshake, never a resumable integration
/// checkpoint.
#[test]
fn reassignment_refuses_an_applying_origin_blocked_hold_without_mutation() {
    let conn = setup();
    seed_task(&conn, "t-reassign-blocked-applying", 1110);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-reassign-blocked-applying", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    for status in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
        TaskExecutionStatus::AwaitingReview,
        TaskExecutionStatus::Approved,
        TaskExecutionStatus::Integrating,
        TaskExecutionStatus::Validating,
        TaskExecutionStatus::Applying,
    ] {
        transition_execution(
            &conn,
            &execution.id,
            status,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
    }
    block_execution(
        &conn,
        &execution.id,
        &backend_actor(),
        "protected merge checkpoint refused",
        None,
    )
    .unwrap();

    let error = reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::Ollama),
            model: None,
            profile_id: None,
        },
        "cannot self-serve an integration checkpoint",
        &backend_actor(),
    )
    .expect_err("an Applying-origin hold is not a worker-acceptance handshake");
    assert!(error.to_string().contains("not a resumable worker state"));

    let unchanged = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(unchanged.status, TaskExecutionStatus::Blocked);
    assert_eq!(
        unchanged.blocked_from_status,
        Some(TaskExecutionStatus::Applying)
    );
    assert_eq!(unchanged.blocked_reason_code, None);
}

/// A malformed `Blocked` row — `awaiting_worker_acceptance` attached to a hold
/// whose checkpoint is NOT `Provisioning` — must still be refused. KT-640 only
/// widens the resumable set for the code, not for every origin it might (by a
/// bug elsewhere) end up paired with; the checkpoint guard in
/// `transition_execution` is the real backstop here, not the reason code.
#[test]
fn reassignment_refuses_a_blocked_awaiting_acceptance_hold_with_a_non_provisioning_checkpoint() {
    let conn = setup();
    seed_task(&conn, "t-reassign-blocked-malformed", 1111);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-reassign-blocked-malformed", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    for status in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
        TaskExecutionStatus::AwaitingReview,
        TaskExecutionStatus::Approved,
        TaskExecutionStatus::Integrating,
        TaskExecutionStatus::Validating,
        TaskExecutionStatus::Applying,
    ] {
        transition_execution(
            &conn,
            &execution.id,
            status,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
    }
    // An Applying-origin block that (wrongly) carries the CLI-acceptance code —
    // this combination never arises from the real KT-328/KT-319 handshakes,
    // which only ever block from Provisioning; it is constructed here to prove
    // the guard does not trust the code alone.
    block_execution(
        &conn,
        &execution.id,
        &backend_actor(),
        "malformed: acceptance code on a non-Provisioning checkpoint",
        Some(BlockedReasonCode::AwaitingWorkerAcceptance),
    )
    .unwrap();

    let error = reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::Ollama),
            model: None,
            profile_id: None,
        },
        "cannot self-serve a malformed checkpoint",
        &backend_actor(),
    )
    .expect_err("a non-Provisioning checkpoint must refuse even with the acceptance code");
    assert!(
        error.to_string().contains("illegal Blocked resume"),
        "{error}"
    );

    let unchanged = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(unchanged.status, TaskExecutionStatus::Blocked);
    assert_eq!(
        unchanged.blocked_from_status,
        Some(TaskExecutionStatus::Applying)
    );
    assert_eq!(
        unchanged.blocked_reason_code,
        Some(BlockedReasonCode::AwaitingWorkerAcceptance)
    );
}

#[test]
fn timeout_scan_reports_activity_total_review_and_human_wait_distinctly() {
    let conn = setup();
    let past = "2020-01-01T00:00:00Z";
    for (idx, status) in ["Working", "Working", "AwaitingReview", "Escalated"]
        .into_iter()
        .enumerate()
    {
        let task = format!("t-timeout-{idx}");
        seed_task(&conn, &task, 1200 + idx as i64);
        let execution = launch_single_task(
            &conn,
            &LaunchSingleTaskInput::new(&task, DISC),
            &backend_actor(),
        )
        .unwrap()
        .execution;
        conn.execute(
            "UPDATE task_executions SET status = ?2 WHERE id = ?1",
            params![execution.id, status],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_execution_recovery (task_execution_id, recovery_action, \
                 recovery_reason, last_activity_at, total_deadline_at, activity_deadline_at, \
                 review_deadline_at, human_wait_started_at, assignment_generation, pending, updated_at) \
             VALUES (?1, 'resume_worker', 'clock fixture', ?2, ?3, ?4, ?5, ?6, 0, 0, ?2)",
            params![
                execution.id,
                past,
                if idx == 1 { Some(past) } else { None },
                if idx == 0 { Some(past) } else { None },
                if idx == 2 { Some(past) } else { None },
                if idx == 3 { Some(past) } else { None },
            ],
        )
        .unwrap();
        if idx == 3 {
            let run_id = execution.orchestration_run_id;
            set_resilience_policy(
                &conn,
                &run_id,
                &OrchestrationResiliencePolicy {
                    human_wait_timeout_secs: Some(1),
                    ..Default::default()
                },
            )
            .unwrap();
        }
    }
    let expired = expired_execution_timeouts(&conn, Utc::now()).unwrap();
    let kinds: Vec<ExecutionTimeoutKind> = expired.into_iter().map(|(_, kind)| kind).collect();
    assert!(kinds.contains(&ExecutionTimeoutKind::Activity));
    assert!(kinds.contains(&ExecutionTimeoutKind::TotalDuration));
    assert!(kinds.contains(&ExecutionTimeoutKind::ReviewWait));
    assert!(kinds.contains(&ExecutionTimeoutKind::HumanWait));
}

#[test]
fn activity_watchdog_interrupts_a_silent_dispatched_worker_and_settles_its_dispatch() {
    let conn = setup();
    seed_task(&conn, "t-watchdog", 1210);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-watchdog", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    conn.execute(
        "INSERT INTO discussions (id, title, agent, created_at, updated_at)
         VALUES ('d-watchdog-child', 'Worker', 'Codex', ?1, ?1)",
        [Utc::now().to_rfc3339()],
    )
    .unwrap();
    let trigger = crate::models::DiscussionMessage {
        recovered_partial: false,
        session_tokens_at_message: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
        model: None,
        lint_report: None,
        id: "watchdog-trigger".into(),
        role: crate::models::MessageRole::User,
        channel: crate::models::MessageChannel::Main,
        content: "work".into(),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        auth_mode: None,
        model_tier: None,
        cost_usd: None,
        author_pseudo: None,
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        target_agent: None,
        reply_to_message_id: None,
    };
    crate::db::discussions::insert_message(&conn, "d-watchdog-child", &trigger).unwrap();
    crate::db::agent_dispatch::enqueue(
        &conn,
        crate::db::agent_dispatch::NewAgentDispatchJob {
            id: "watchdog-dispatch",
            discussion_id: "d-watchdog-child",
            trigger_message_id: "watchdog-trigger",
            trigger_sort_order: 0,
            dedupe_key: "watchdog:dispatch",
            agent_override: Some(&AgentType::Codex),
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )
    .unwrap();
    crate::db::agent_dispatch::claim(&conn, "watchdog-dispatch").unwrap();
    crate::db::agent_dispatch::mark_agent_started(&conn, "watchdog-dispatch").unwrap();
    conn.execute(
        "UPDATE task_executions
         SET status = 'Working', sub_discussion_id = 'd-watchdog-child',
             dispatch_job_id = 'watchdog-dispatch' WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_execution_recovery (
             task_execution_id, recovery_action, recovery_reason, last_activity_at,
             activity_deadline_at, pending, updated_at
         ) VALUES (?1, 'resume_worker', 'fixture', '2020-01-01T00:00:00Z',
                   '2020-01-01T00:00:00Z', 0, '2020-01-01T00:00:00Z')",
        [&execution.id],
    )
    .unwrap();

    // KT-1247 — a silent worker is interrupted on the FIRST expiry (no blind
    // redispatch) and stays resumable: Working origin, resume_worker, pending.
    assert!(apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::Activity).unwrap());
    let interrupted = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(interrupted.status, TaskExecutionStatus::Interrupted);
    assert_eq!(
        interrupted.interrupted_from_status,
        Some(TaskExecutionStatus::Working)
    );
    let job = crate::db::agent_dispatch::get(&conn, "watchdog-dispatch")
        .unwrap()
        .unwrap();
    assert_eq!(
        job.status,
        crate::db::agent_dispatch::DispatchStatus::Failed
    );
    assert_eq!(job.failure_kind.as_deref(), Some("dispatch_stalled"));
    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        recovery.recovery_action,
        ExecutionRecoveryAction::ResumeWorker
    );
    assert_eq!(recovery.recovery_reason, "activity_timeout");
    assert!(recovery.pending);
    assert_eq!(recovery.watchdog_redispatches, 0);
    assert!(recovery.activity_deadline_at.is_none());
}

fn parent_room_alerts(conn: &Connection) -> Vec<String> {
    let mut stmt = conn
        .prepare(
            "SELECT content FROM messages WHERE discussion_id = ?1 \
             AND id LIKE 'orch-principal-timeout:%' ORDER BY sort_order",
        )
        .unwrap();
    stmt.query_map([DISC], |row| row.get::<_, String>(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
#[serial_test::serial(task_timeout_env)]
fn a_run_without_a_policy_still_gets_the_default_activity_deadline() {
    let conn = setup();
    let execution = working_execution(&conn, "t-default-clock", 1300);
    let policy = get_resilience_policy(&conn, &execution.orchestration_run_id).unwrap();
    assert_eq!(policy.activity_timeout_secs, None, "no policy row exists");

    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap();
    let deadline = recovery
        .activity_deadline_at
        .expect("the default arms the activity clock");
    let armed = (deadline - recovery.last_activity_at).num_seconds();
    assert_eq!(armed, i64::from(default_activity_timeout_secs()));
    assert_eq!(armed, i64::from(DEFAULT_ACTIVITY_TIMEOUT_SECS));
}

/// A worker inside one long tool call (a cold `cargo build` under load) is
/// busy, not silent; past the in-flight cap a stuck tool is caught again.
#[test]
fn a_tool_still_running_is_activity_until_its_cap() {
    let conn = setup();
    let execution = working_execution(&conn, "t-tool-in-flight", 1302);
    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) \
         VALUES ('msg-tool', ?1, 'User', 'work', '2026-01-01T00:00:00Z', 1)",
        [DISC],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id, \
             trigger_sort_order, dedupe_key, chain_prompt_ids_json, status, available_at, \
             created_at, updated_at) VALUES ('dispatch-tool', ?1, 'msg-tool', 1, \
             'tool-dedupe', '[]', 'Running', '2026-01-01T00:00:00Z', \
             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [DISC],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions SET dispatch_job_id = 'dispatch-tool' WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();
    let past = (Utc::now() - chrono::Duration::minutes(30)).to_rfc3339();
    conn.execute(
        "UPDATE task_execution_recovery SET activity_deadline_at = ?2 WHERE task_execution_id = ?1",
        params![execution.id, past],
    )
    .unwrap();
    let set_phase = |phase: &str, minutes_ago: i64| {
        let at = (Utc::now() - chrono::Duration::minutes(minutes_ago)).to_rfc3339();
        conn.execute(
            "UPDATE agent_dispatch_jobs SET progress_phase = ?1, last_progress_at = ?2 \
             WHERE id = 'dispatch-tool'",
            params![phase, at],
        )
        .unwrap();
    };
    let expired_ids = || -> Vec<String> {
        expired_execution_timeouts(&conn, Utc::now())
            .unwrap()
            .into_iter()
            .filter(|(_, kind)| *kind == ExecutionTimeoutKind::Activity)
            .map(|(id, _)| id)
            .collect()
    };

    // A tool started 25 min ago and still running: busy.
    set_phase("tool_activity", 25);
    assert!(
        !expired_ids().contains(&execution.id),
        "a running tool is activity"
    );

    // The same tool past the cap: hung, silent again.
    set_phase(
        "tool_activity",
        i64::from(tool_in_flight_cap_secs()) / 60 + 5,
    );
    assert!(
        expired_ids().contains(&execution.id),
        "a tool past the cap is hung"
    );

    // Between tools, the activity deadline alone decides.
    set_phase("upstream_wait", 25);
    assert!(
        expired_ids().contains(&execution.id),
        "no tool in flight: silent"
    );
}

/// A `Working` execution whose worker dispatch is still `Pending` — the shape of
/// an execution held back by the task-worker cap (KT-1689) — with the activity
/// deadline long expired, as it is after a 30-minute wait.
fn queued_working_execution(
    conn: &Connection,
    task: &str,
    number: i64,
    queued_minutes_ago: i64,
) -> TaskExecution {
    let execution = working_execution(conn, task, number);
    let child = format!("d-{task}-child");
    let job = format!("dispatch-{task}");
    let created = (Utc::now() - chrono::Duration::minutes(queued_minutes_ago)).to_rfc3339();
    conn.execute(
        "INSERT INTO discussions (id, title, agent, created_at, updated_at) \
         VALUES (?1, 'Worker', 'Codex', ?2, ?2)",
        params![child, created],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) \
         VALUES (?1, ?2, 'User', 'work', ?3, 1)",
        params![format!("msg-{task}"), child, created],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id, \
             trigger_sort_order, dedupe_key, chain_prompt_ids_json, status, available_at, \
             created_at, updated_at, progress_phase, progress_detail) \
         VALUES (?1, ?2, ?3, 1, ?4, '[]', 'Pending', ?5, ?5, ?5, 'queued', 'task_worker_limit:2/2')",
        params![job, child, format!("msg-{task}"), format!("dedupe-{task}"), created],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions SET sub_discussion_id = ?2, dispatch_job_id = ?3 WHERE id = ?1",
        params![execution.id, child, job],
    )
    .unwrap();
    let past = (Utc::now() - chrono::Duration::minutes(30)).to_rfc3339();
    conn.execute(
        "UPDATE task_execution_recovery SET activity_deadline_at = ?2 WHERE task_execution_id = ?1",
        params![execution.id, past],
    )
    .unwrap();
    get_task_execution(conn, &execution.id).unwrap().unwrap()
}

fn expired_kinds(conn: &Connection, exec_id: &str) -> Vec<ExecutionTimeoutKind> {
    expired_execution_timeouts(conn, Utc::now())
        .unwrap()
        .into_iter()
        .filter(|(id, _)| id == exec_id)
        .map(|(_, kind)| kind)
        .collect()
}

#[test]
fn an_execution_queued_for_a_worker_slot_is_never_interrupted_by_the_activity_clock() {
    let conn = setup();
    // Queued for 50 min: past the 20-min activity timeout, well inside the queue deadline.
    let execution = queued_working_execution(&conn, "t-queued-clock", 1690, 50);

    assert!(
        expired_kinds(&conn, &execution.id).is_empty(),
        "a queued worker is not silent"
    );
    // Even when the scan raced the claim, applying the clock refuses a queued job.
    assert!(
        !apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::Activity).unwrap()
    );
    let after = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(after.status, TaskExecutionStatus::Working);
    let job = crate::db::agent_dispatch::get(&conn, "dispatch-t-queued-clock")
        .unwrap()
        .unwrap();
    assert_eq!(
        job.status,
        crate::db::agent_dispatch::DispatchStatus::Pending
    );
    assert!(
        parent_room_alerts(&conn).is_empty(),
        "no alert before the queue deadline"
    );
}

#[test]
fn the_activity_clock_starts_when_the_queued_worker_is_claimed() {
    let conn = setup();
    let execution = queued_working_execution(&conn, "t-claim-clock", 1691, 50);

    let claimed = crate::db::agent_dispatch::claim(&conn, "dispatch-t-claim-clock").unwrap();
    assert!(claimed.is_some(), "the free slot admits the queued job");
    let deadline = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap()
        .activity_deadline_at
        .expect("the clock is armed");
    let armed = (deadline - Utc::now()).num_seconds();
    assert!(
        armed > i64::from(DEFAULT_ACTIVITY_TIMEOUT_SECS) - 60,
        "a full activity window starts at the claim, got {armed}s"
    );
    assert!(expired_kinds(&conn, &execution.id).is_empty());

    // The worker then stays silent for a whole window: the clock fires as before.
    let past = (Utc::now() - chrono::Duration::minutes(1)).to_rfc3339();
    conn.execute(
        "UPDATE task_execution_recovery SET activity_deadline_at = ?2 WHERE task_execution_id = ?1",
        params![execution.id, past],
    )
    .unwrap();
    assert_eq!(
        expired_kinds(&conn, &execution.id),
        vec![ExecutionTimeoutKind::Activity]
    );
}

#[test]
fn an_execution_provisioning_its_lane_is_never_interrupted_by_the_activity_clock() {
    let conn = setup();
    seed_task(&conn, "t-warm-clock", 1692);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-warm-clock", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    // An explicit policy arms the clock in every status; the first build and the
    // build-slot wait (`Provisioning`) still outlast it.
    set_resilience_policy(
        &conn,
        &execution.orchestration_run_id,
        &OrchestrationResiliencePolicy {
            activity_timeout_secs: Some(60),
            ..Default::default()
        },
    )
    .unwrap();
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    let past = (Utc::now() - chrono::Duration::minutes(40)).to_rfc3339();
    conn.execute(
        "UPDATE task_execution_recovery SET activity_deadline_at = ?2 WHERE task_execution_id = ?1",
        params![execution.id, past],
    )
    .unwrap();
    assert!(expired_kinds(&conn, &execution.id).is_empty());
    assert!(
        !apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::Activity).unwrap()
    );
    assert_eq!(
        get_task_execution(&conn, &execution.id)
            .unwrap()
            .unwrap()
            .status,
        TaskExecutionStatus::Provisioning
    );
}

#[test]
#[serial_test::serial(task_timeout_env)]
fn a_queue_past_its_own_deadline_alerts_the_principal_once_without_interrupting() {
    let conn = setup();
    let hours = i64::from(DEFAULT_QUEUE_TIMEOUT_SECS) / 3600;
    let execution = queued_working_execution(&conn, "t-queue-deadline", 1693, (hours + 1) * 60);

    assert_eq!(
        expired_kinds(&conn, &execution.id),
        vec![ExecutionTimeoutKind::QueueWait],
        "a queue past the deadline is reported, not an activity timeout"
    );
    assert!(
        apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::QueueWait).unwrap()
    );

    let after = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(
        after.status,
        TaskExecutionStatus::Working,
        "not interrupted"
    );
    assert_eq!(
        crate::db::agent_dispatch::get(&conn, "dispatch-t-queue-deadline")
            .unwrap()
            .unwrap()
            .status,
        crate::db::agent_dispatch::DispatchStatus::Pending,
        "the dispatch stays queued"
    );
    let alerts = parent_room_alerts(&conn);
    assert_eq!(alerts.len(), 1);
    assert!(alerts[0].contains("task_worker_limit:2/2"), "{}", alerts[0]);
    assert!(alerts[0].contains("#1"), "queue position: {}", alerts[0]);

    // One event per dispatch: neither the scan nor a second apply repeats it.
    assert!(expired_kinds(&conn, &execution.id).is_empty());
    assert!(
        !apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::QueueWait).unwrap()
    );
    assert_eq!(parent_room_alerts(&conn).len(), 1);
}

#[test]
#[serial_test::serial(task_timeout_env)]
fn the_queue_deadline_is_configurable_through_the_environment() {
    let conn = setup();
    let execution = queued_working_execution(&conn, "t-queue-env", 1694, 90);
    assert!(expired_kinds(&conn, &execution.id).is_empty());
    let _env = TimeoutEnv::set("KRONN_TASK_QUEUE_TIMEOUT_SECS", "3600");
    assert_eq!(default_queue_timeout_secs(), 3600);
    assert_eq!(
        expired_kinds(&conn, &execution.id),
        vec![ExecutionTimeoutKind::QueueWait]
    );
}

#[test]
fn a_campaign_policy_overrides_the_default_activity_deadline() {
    let conn = setup();
    seed_task(&conn, "t-policy-clock", 1301);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-policy-clock", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    set_resilience_policy(
        &conn,
        &execution.orchestration_run_id,
        &OrchestrationResiliencePolicy {
            activity_timeout_secs: Some(90),
            ..Default::default()
        },
    )
    .unwrap();
    for to in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
    ] {
        transition_execution(
            &conn,
            &execution.id,
            to,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
    }
    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap();
    let armed = (recovery.activity_deadline_at.unwrap() - recovery.last_activity_at).num_seconds();
    assert_eq!(armed, 90);
}

/// Sets a process-wide timeout variable for one test and puts it back on drop
/// (also on panic). Only used under `serial(task_timeout_env)`.
struct TimeoutEnv(&'static str);

impl TimeoutEnv {
    fn set(name: &'static str, value: &str) -> Self {
        crate::core::child_env::set_var(name, value);
        TimeoutEnv(name)
    }
}

impl Drop for TimeoutEnv {
    fn drop(&mut self) {
        crate::core::child_env::remove_var(self.0);
    }
}

fn armed_activity_secs(conn: &Connection, execution: &TaskExecution) -> i64 {
    let recovery = get_execution_recovery(conn, &execution.id)
        .unwrap()
        .unwrap();
    (recovery.activity_deadline_at.unwrap() - recovery.last_activity_at).num_seconds()
}

fn armed_review_secs(conn: &Connection, execution: &TaskExecution) -> i64 {
    let recovery = get_execution_recovery(conn, &execution.id)
        .unwrap()
        .unwrap();
    (recovery.review_deadline_at.unwrap() - recovery.last_activity_at).num_seconds()
}

fn into_review(conn: &Connection, execution: &TaskExecution) {
    transition_execution(
        conn,
        &execution.id,
        TaskExecutionStatus::AwaitingReview,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
}

#[test]
#[serial_test::serial(task_timeout_env)]
fn the_global_activity_timeout_env_moves_the_default_and_the_policy_still_wins() {
    let conn = setup();
    {
        let _env = TimeoutEnv::set("KRONN_TASK_ACTIVITY_TIMEOUT_SECS", "7777");
        assert_eq!(default_activity_timeout_secs(), 7777);

        // A run with no policy row is armed from the environment, not the const.
        let execution = working_execution(&conn, "t-env-activity", 1330);
        assert_eq!(armed_activity_secs(&conn, &execution), 7777);

        // A campaign policy keeps priority over the global value.
        seed_task(&conn, "t-env-activity-policy", 1331);
        let overridden = launch_single_task(
            &conn,
            &LaunchSingleTaskInput::new("t-env-activity-policy", DISC),
            &backend_actor(),
        )
        .unwrap()
        .execution;
        set_resilience_policy(
            &conn,
            &overridden.orchestration_run_id,
            &OrchestrationResiliencePolicy {
                activity_timeout_secs: Some(90),
                ..Default::default()
            },
        )
        .unwrap();
        for to in [
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
        ] {
            transition_execution(
                &conn,
                &overridden.id,
                to,
                &backend_actor(),
                serde_json::json!({}),
            )
            .unwrap();
        }
        assert_eq!(armed_activity_secs(&conn, &overridden), 90);
    }
    // Back to the built-in default once the variable is gone.
    assert_eq!(
        default_activity_timeout_secs(),
        DEFAULT_ACTIVITY_TIMEOUT_SECS
    );
}

#[test]
#[serial_test::serial(task_timeout_env)]
fn an_unusable_activity_timeout_env_falls_back_to_the_built_in_default() {
    for bad in ["0", "-5", "abc", "", "  ", "12.5"] {
        let _env = TimeoutEnv::set("KRONN_TASK_ACTIVITY_TIMEOUT_SECS", bad);
        assert_eq!(
            default_activity_timeout_secs(),
            DEFAULT_ACTIVITY_TIMEOUT_SECS,
            "{bad:?} must not disable or corrupt the activity clock"
        );
    }
    // Surrounding whitespace is tolerated.
    let _env = TimeoutEnv::set("KRONN_TASK_ACTIVITY_TIMEOUT_SECS", " 300 ");
    assert_eq!(default_activity_timeout_secs(), 300);
}

#[test]
#[serial_test::serial(task_timeout_env)]
fn the_global_review_timeout_env_moves_the_default_and_the_policy_still_wins() {
    let conn = setup();
    {
        let _env = TimeoutEnv::set("KRONN_TASK_REVIEW_TIMEOUT_SECS", "8888");
        assert_eq!(default_review_timeout_secs(), 8888);
        let execution = working_execution(&conn, "t-env-review", 1332);
        into_review(&conn, &execution);
        assert_eq!(armed_review_secs(&conn, &execution), 8888);

        // The campaign's review timeout keeps priority over the global value.
        let with_policy = working_execution(&conn, "t-env-review-policy", 1333);
        set_resilience_policy(
            &conn,
            &with_policy.orchestration_run_id,
            &OrchestrationResiliencePolicy {
                review_timeout_secs: Some(120),
                ..Default::default()
            },
        )
        .unwrap();
        into_review(&conn, &with_policy);
        assert_eq!(armed_review_secs(&conn, &with_policy), 120);
    }
    assert_eq!(default_review_timeout_secs(), DEFAULT_REVIEW_TIMEOUT_SECS);

    for bad in ["0", "abc", ""] {
        let _env = TimeoutEnv::set("KRONN_TASK_REVIEW_TIMEOUT_SECS", bad);
        assert_eq!(
            default_review_timeout_secs(),
            DEFAULT_REVIEW_TIMEOUT_SECS,
            "{bad:?} must fall back to the built-in review default"
        );
    }
}

#[test]
fn a_silent_working_worker_is_interrupted_resumable_and_the_principal_is_told() {
    let conn = setup();
    let execution = working_execution(&conn, "t-silent", 1302);
    conn.execute(
        "UPDATE task_execution_recovery SET activity_deadline_at = '2020-01-01T00:00:00Z' \
         WHERE task_execution_id = ?1",
        [&execution.id],
    )
    .unwrap();

    let expired = expired_execution_timeouts(&conn, Utc::now()).unwrap();
    assert_eq!(
        expired,
        vec![(execution.id.clone(), ExecutionTimeoutKind::Activity)]
    );
    assert!(apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::Activity).unwrap());

    let after = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(after.status, TaskExecutionStatus::Interrupted);
    assert_eq!(
        after.interrupted_from_status,
        Some(TaskExecutionStatus::Working)
    );
    assert_eq!(after.workspace_id, execution.workspace_id, "worktree kept");
    assert_eq!(after.child_branch, execution.child_branch, "branch kept");
    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        recovery.recovery_action,
        ExecutionRecoveryAction::ResumeWorker
    );
    assert!(recovery.pending);

    let alerts = parent_room_alerts(&conn);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    for option in [
        "task_exec_resume",
        "task_exec_reassign",
        "Reprendre la main",
    ] {
        assert!(
            alerts[0].contains(option),
            "{option} missing: {}",
            alerts[0]
        );
    }
    assert!(alerts[0].contains(&execution.id));

    // An interrupted row is not silent: the scan no longer reports it.
    assert!(expired_execution_timeouts(&conn, Utc::now())
        .unwrap()
        .is_empty());
}

#[test]
fn activity_pushes_the_deadline_and_a_pushed_deadline_is_not_applied() {
    let conn = setup();
    let execution = working_execution(&conn, "t-active", 1303);
    conn.execute(
        "UPDATE task_execution_recovery SET activity_deadline_at = '2020-01-01T00:00:00Z' \
         WHERE task_execution_id = ?1",
        [&execution.id],
    )
    .unwrap();
    assert_eq!(
        expired_execution_timeouts(&conn, Utc::now()).unwrap().len(),
        1
    );

    // The worker speaks in its room: the clock moves forward.
    let room = "d-active-room";
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) VALUES (?1, 'W', ?2, ?2)",
        params![room, Utc::now().to_rfc3339()],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions SET sub_discussion_id = ?2 WHERE id = ?1",
        params![execution.id, room],
    )
    .unwrap();
    note_room_activity(&conn, room).unwrap();

    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap();
    assert!(recovery.activity_deadline_at.unwrap() > Utc::now());
    assert!(expired_execution_timeouts(&conn, Utc::now())
        .unwrap()
        .is_empty());

    // A stale scan result must not interrupt a worker that just proved alive.
    assert!(
        !apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::Activity).unwrap()
    );
    assert_eq!(
        get_task_execution(&conn, &execution.id)
            .unwrap()
            .unwrap()
            .status,
        TaskExecutionStatus::Working
    );
    assert!(parent_room_alerts(&conn).is_empty());
}

#[test]
fn a_delivered_attempt_is_never_interrupted_by_the_activity_clock() {
    let conn = setup();
    let execution = working_execution(&conn, "t-delivered", 1304);
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::AwaitingReview,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    conn.execute(
        "UPDATE task_execution_recovery SET activity_deadline_at = '2020-01-01T00:00:00Z' \
         WHERE task_execution_id = ?1",
        [&execution.id],
    )
    .unwrap();

    assert!(expired_execution_timeouts(&conn, Utc::now())
        .unwrap()
        .is_empty());
    assert!(
        !apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::Activity).unwrap()
    );
    assert_eq!(
        get_task_execution(&conn, &execution.id)
            .unwrap()
            .unwrap()
            .status,
        TaskExecutionStatus::AwaitingReview
    );
    assert!(parent_room_alerts(&conn).is_empty());
}

#[test]
fn an_interrupted_silent_worker_resumes_to_working_and_rearms_the_clock() {
    let conn = setup();
    let execution = working_execution(&conn, "t-resume", 1305);
    conn.execute(
        "UPDATE task_execution_recovery SET activity_deadline_at = '2020-01-01T00:00:00Z' \
         WHERE task_execution_id = ?1",
        [&execution.id],
    )
    .unwrap();
    assert!(apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::Activity).unwrap());

    // `interrupted_resume_allowed` holds for the exact origin: resume.
    assert!(TaskExecutionStatus::interrupted_resume_allowed(
        TaskExecutionStatus::Working,
        TaskExecutionStatus::Working
    ));
    assert!(transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({ "recovery": "resume_worker" }),
    )
    .unwrap());
    let resumed = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(resumed.status, TaskExecutionStatus::Working);
    assert_eq!(resumed.interrupted_from_status, None);
    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap();
    assert!(
        recovery.activity_deadline_at.unwrap() > Utc::now(),
        "the resumed worker owes activity again"
    );
}

#[test]
fn an_interrupted_silent_worker_can_be_reassigned() {
    let conn = setup();
    let execution = working_execution(&conn, "t-reassign", 1306);
    conn.execute(
        "UPDATE task_execution_recovery SET activity_deadline_at = '2020-01-01T00:00:00Z' \
         WHERE task_execution_id = ?1",
        [&execution.id],
    )
    .unwrap();
    assert!(apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::Activity).unwrap());

    reassign_execution_worker(
        &conn,
        &execution.id,
        &CampaignWorkerSelection {
            target: MessageTarget::agent(AgentType::Codex),
            model: None,
            profile_id: None,
        },
        "the worker went silent",
        &backend_actor(),
    )
    .expect("reassignment is allowed from the interrupted row");
    let reassigned = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(reassigned.workspace_id, execution.workspace_id);
    assert_eq!(reassigned.child_branch, execution.child_branch);
}

#[test]
#[serial_test::serial(task_timeout_env)]
fn an_unreviewed_delivery_alerts_the_principal_without_deciding() {
    let conn = setup();
    let execution = working_execution(&conn, "t-review-wait", 1307);
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::AwaitingReview,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    // The default review clock is armed by the transition itself.
    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap();
    let armed = (recovery.review_deadline_at.unwrap() - recovery.last_activity_at).num_seconds();
    assert_eq!(armed, i64::from(default_review_timeout_secs()));

    conn.execute(
        "UPDATE task_execution_recovery SET review_deadline_at = '2020-01-01T00:00:00Z' \
         WHERE task_execution_id = ?1",
        [&execution.id],
    )
    .unwrap();
    assert_eq!(
        expired_execution_timeouts(&conn, Utc::now()).unwrap(),
        vec![(execution.id.clone(), ExecutionTimeoutKind::ReviewWait)]
    );
    assert!(
        apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::ReviewWait).unwrap()
    );

    // No review row and no approval: only an alert, the delivery is not touched.
    let reviews: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_execution_reviews WHERE task_execution_id = ?1",
            [&execution.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(reviews, 0);
    // KT-1293 — the alert names `task_exec_review`, which only accepts an
    // `AwaitingReview` row: the timeout must not move the execution.
    let after = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(after.status, TaskExecutionStatus::AwaitingReview);
    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap();
    assert_eq!(recovery.recovery_reason, "review_wait_timeout");
    assert!(!recovery.pending);
    assert!(recovery.review_deadline_at.is_none());
    let alerts = parent_room_alerts(&conn);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].contains("task_exec_review"), "{}", alerts[0]);
    assert!(alerts[0].contains("AwaitingReview"), "{}", alerts[0]);

    // Notified once: the disarmed clock is never reported again.
    assert!(expired_execution_timeouts(&conn, Utc::now())
        .unwrap()
        .is_empty());
    assert_eq!(parent_room_alerts(&conn).len(), 1);
}

/// KT-1316 — the alert is posted in the parent room's own language, French
/// being the default of a discussion and English what a configured `en` reads.
#[test]
#[serial_test::serial(task_timeout_env)]
fn the_review_wait_alert_follows_the_parent_rooms_language() {
    for (code, expected, absent) in [
        ("en", "Orchestration event", "Événement"),
        ("fr", "Événement d'orchestration", "Orchestration event"),
    ] {
        let conn = setup();
        conn.execute(
            "UPDATE discussions SET language = ?2 WHERE id = ?1",
            rusqlite::params![DISC, code],
        )
        .unwrap();
        let execution = working_execution(&conn, "t-review-lang", 1316);
        transition_execution(
            &conn,
            &execution.id,
            TaskExecutionStatus::AwaitingReview,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
        conn.execute(
            "UPDATE task_execution_recovery SET review_deadline_at = '2020-01-01T00:00:00Z' \
             WHERE task_execution_id = ?1",
            [&execution.id],
        )
        .unwrap();
        assert!(
            apply_execution_timeout(&conn, &execution.id, ExecutionTimeoutKind::ReviewWait)
                .unwrap()
        );
        let alerts = parent_room_alerts(&conn);
        assert_eq!(alerts.len(), 1, "{alerts:?}");
        assert!(alerts[0].contains(expected), "{code}: {}", alerts[0]);
        assert!(!alerts[0].contains(absent), "{code}: {}", alerts[0]);
        if code == "en" {
            assert!(
                alerts[0].contains("waiting for your review"),
                "{}",
                alerts[0]
            );
        }
    }
}

#[test]
fn hard_quota_creates_an_immediate_human_wait_checkpoint() {
    let conn = setup();
    seed_task(&conn, "t-quota", 1211);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-quota", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    let now = Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO discussions (id, title, agent, created_at, updated_at)
         VALUES ('d-quota-child', 'Quota worker', 'Codex', ?1, ?1)",
        [&now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages
         (id, discussion_id, role, content, timestamp, sort_order, received_at)
         VALUES ('quota-trigger', 'd-quota-child', 'User', 'work', ?1, 1, ?1)",
        [&now],
    )
    .unwrap();
    crate::db::agent_dispatch::enqueue_for_latest_user(
        &conn,
        crate::db::agent_dispatch::NewLatestUserDispatch {
            id: "quota-dispatch",
            discussion_id: "d-quota-child",
            dedupe_key: "quota:dispatch",
            agent_override: Some(&AgentType::Codex),
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions
         SET sub_discussion_id = 'd-quota-child', dispatch_job_id = 'quota-dispatch'
         WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();

    let escalated = escalate_execution_for_dispatch_quota(&conn, "quota-dispatch", "Codex", None)
        .unwrap()
        .expect("the dispatch belongs to an execution");
    assert_eq!(escalated.0, execution.id);
    assert_eq!(escalated.1, DISC);
    assert_eq!(
        get_task_execution(&conn, &execution.id)
            .unwrap()
            .unwrap()
            .status,
        TaskExecutionStatus::Escalated
    );
    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .expect("quota escalation persists a human checkpoint");
    assert_eq!(
        recovery.recovery_action,
        ExecutionRecoveryAction::AwaitHuman
    );
    assert_eq!(recovery.recovery_reason, "quota_exhausted:Codex");
    assert!(recovery.human_wait_started_at.is_some());
    assert!(!recovery.pending);
}

// ── KT-515 — `provider_has_open_quota_exhaustion`: the honest availability
// signal behind `agent_list`, launch preflight and reassignment. ──

/// Launches a task pinned to `provider` and drives it to `Working`, mirroring
/// the shape `commit_provisioning_checkpoint` leaves behind — without the full
/// dispatch/discussion apparatus `hard_quota_creates_an_immediate_human_wait_checkpoint`
/// needs to exercise `escalate_execution_for_dispatch_quota` itself.
fn launch_working_execution_for(
    conn: &Connection,
    task_id: &str,
    number: i64,
    provider: &str,
) -> String {
    seed_task(conn, task_id, number);
    let mut input = LaunchSingleTaskInput::new(task_id, DISC);
    input.worker_agent_type = Some(provider.to_string());
    let execution = launch_single_task(conn, &input, &backend_actor())
        .unwrap()
        .execution;
    transition_execution(
        conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    transition_execution(
        conn,
        &execution.id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    execution.id
}

/// Moves `exec_id` to `Escalated` and stamps `reason` on its recovery row,
/// exactly as `escalate_execution_for_dispatch_quota` does but without
/// requiring a real dispatch job — lets each scenario below name its own
/// `recovery_reason` directly.
fn escalate_with_reason(conn: &Connection, exec_id: &str, reason: &str) {
    transition_execution(
        conn,
        exec_id,
        TaskExecutionStatus::Escalated,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    let now = Utc::now().to_rfc3339();
    let signal_generation = reason
        .strip_prefix("quota_exhausted:")
        .map(|provider| {
            conn.execute(
                "INSERT INTO provider_quota_generations (provider, latest_generation) VALUES (?1, 1) \
                 ON CONFLICT(provider) DO UPDATE SET latest_generation = MAX(latest_generation, 1)",
                [provider],
            )
            .unwrap();
            1
        })
        .unwrap_or(0);
    conn.execute(
        "INSERT INTO task_execution_recovery (
             task_execution_id, recovery_action, recovery_reason, last_activity_at,
             assignment_generation, watchdog_redispatches, human_wait_started_at,
             pending, updated_at, quota_signal_generation
         ) VALUES (?1, 'await_human', ?2, ?3, 0, 0, ?3, 0, ?3, ?4)
         ON CONFLICT(task_execution_id) DO UPDATE SET
             recovery_action = 'await_human', recovery_reason = excluded.recovery_reason,
             activity_deadline_at = NULL, review_deadline_at = NULL,
             total_deadline_at = NULL, human_wait_started_at = ?3,
             pending = 0, updated_at = ?3,
             quota_signal_generation = excluded.quota_signal_generation",
        params![exec_id, reason, now, signal_generation],
    )
    .unwrap();
}

fn attach_quota_dispatch(conn: &Connection, execution_id: &str, provider: AgentType) -> String {
    let now = Utc::now().to_rfc3339();
    let discussion_id = format!("quota-child-{execution_id}");
    let dispatch_id = format!("quota-dispatch-{execution_id}");
    conn.execute(
        "INSERT INTO discussions (id, title, agent, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
        params![
            discussion_id,
            "Quota worker",
            agent_type_to_db(&provider),
            now
        ],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order, received_at) \
         VALUES (?1, ?2, 'User', 'work', ?3, 1, ?3)",
        params![format!("quota-trigger-{execution_id}"), discussion_id, now],
    )
    .unwrap();
    crate::db::agent_dispatch::enqueue_for_latest_user(
        conn,
        crate::db::agent_dispatch::NewLatestUserDispatch {
            id: &dispatch_id,
            discussion_id: &discussion_id,
            dedupe_key: &format!("quota:{execution_id}"),
            agent_override: Some(&provider),
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions SET sub_discussion_id = ?2, dispatch_job_id = ?3 WHERE id = ?1",
        params![execution_id, discussion_id, dispatch_id],
    )
    .unwrap();
    dispatch_id
}

#[test]
fn quota_signal_is_absent_without_any_escalation() {
    let conn = setup();
    launch_working_execution_for(&conn, "t-quota-none", 1220, "Codex");
    assert!(!provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());
}

#[test]
fn quota_signal_is_true_after_a_hard_quota_escalation_and_excludable_by_execution() {
    let conn = setup();
    let exec_id = launch_working_execution_for(&conn, "t-quota-hit", 1221, "Codex");
    escalate_with_reason(&conn, &exec_id, "quota_exhausted:Codex");

    assert!(provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());
    // A different provider is unaffected.
    assert!(!provider_has_open_quota_exhaustion(&conn, "ClaudeCode", None).unwrap());
    // Reassigning the exact escalated execution back to Codex must not see
    // its own still-open row as a refusal (KT-515 self-exclusion).
    assert!(!provider_has_open_quota_exhaustion(&conn, "Codex", Some(&exec_id)).unwrap());
}

#[test]
fn quota_signal_ignores_a_non_quota_escalation_reason() {
    let conn = setup();
    let exec_id = launch_working_execution_for(&conn, "t-quota-timeout", 1222, "Codex");
    // Same terminal shape (Escalated) as a real quota rejection, but the
    // upstream failure here is a bounded activity timeout — never quota.
    escalate_with_reason(&conn, &exec_id, "activity_timeout");
    assert!(!provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());
}

#[test]
fn quota_signal_clears_once_the_escalated_execution_is_reassigned_away() {
    let conn = setup();
    let exec_id = launch_working_execution_for(&conn, "t-quota-recovers", 1223, "Codex");
    escalate_with_reason(&conn, &exec_id, "quota_exhausted:Codex");
    assert!(provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());

    // Mirrors `reassign_native_execution`: Escalated -> Working plus clearing
    // the recovery row's pending flag. `recovery_reason` deliberately keeps
    // its old value (like production does) — only the execution status is
    // what this signal actually keys on.
    transition_execution(
        &conn,
        &exec_id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({ "recovery": "worker_reassigned" }),
    )
    .unwrap();
    clear_execution_recovery(&conn, &exec_id, "worker_reassigned").unwrap();

    assert!(!provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());
}

#[test]
fn quota_signal_ignores_terminal_tasks_but_keeps_non_terminal_tasks_blocking() {
    let conn = setup();
    let done = launch_working_execution_for(&conn, "t-quota-done", 1224, "Codex");
    let active = launch_working_execution_for(&conn, "t-quota-active", 1225, "Codex");
    escalate_with_reason(&conn, &done, "quota_exhausted:Codex");
    escalate_with_reason(&conn, &active, "quota_exhausted:Codex");

    conn.execute(
        "UPDATE planning_tasks SET status = 'done' WHERE id = 't-quota-done'",
        [],
    )
    .unwrap();
    assert!(provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());

    conn.execute(
        "UPDATE planning_tasks SET status = 'archived' WHERE id = 't-quota-active'",
        [],
    )
    .unwrap();
    assert!(!provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());
}

#[test]
fn human_rearm_is_idempotent_isolated_and_a_new_quota_failure_blocks_again() {
    let conn = setup();
    let codex = launch_working_execution_for(&conn, "t-quota-rearm", 1226, "Codex");
    let claude = launch_working_execution_for(&conn, "t-quota-other", 1227, "ClaudeCode");
    escalate_with_reason(&conn, &codex, "quota_exhausted:Codex");
    escalate_with_reason(&conn, &claude, "quota_exhausted:ClaudeCode");
    assert!(provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());
    assert!(provider_has_open_quota_exhaustion(&conn, "ClaudeCode", None).unwrap());

    assert!(rearm_provider_quota(
        &conn,
        "Codex",
        "human-confirmation-1",
        "human",
        Some("operator")
    )
    .unwrap());
    assert!(!rearm_provider_quota(
        &conn,
        "Codex",
        "human-confirmation-1",
        "human",
        Some("operator")
    )
    .unwrap());
    assert!(!provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());
    assert!(provider_has_open_quota_exhaustion(&conn, "ClaudeCode", None).unwrap());
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM provider_quota_rearm_events",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1,
        "the replay must leave one audit event"
    );
    assert_eq!(
        get_task_execution(&conn, &codex).unwrap().unwrap().status,
        TaskExecutionStatus::Escalated,
        "re-arming must not restart or rewrite the historical execution"
    );

    clear_execution_recovery(&conn, &codex, "generic_reconciliation").unwrap();
    assert!(
        !provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap(),
        "generic recovery maintenance must not turn acknowledged evidence into a new quota signal"
    );

    let dispatch_id = attach_quota_dispatch(&conn, &codex, AgentType::Codex);
    escalate_execution_for_dispatch_quota(&conn, &dispatch_id, "Codex", None).unwrap();
    assert!(provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());
}

#[test]
fn one_outage_escalating_two_executions_is_lifted_for_both_by_a_single_rearm() {
    // KT-838: each real escalation takes the next generation, so the two
    // executions of one outage carry different ones. Acknowledging the latest
    // generation must lift both, in whichever order they were escalated.
    let conn = setup();
    let first = launch_working_execution_for(&conn, "t-outage-1", 1240, "ClaudeCode");
    let second = launch_working_execution_for(&conn, "t-outage-2", 1241, "ClaudeCode");
    let first_dispatch = attach_quota_dispatch(&conn, &first, AgentType::ClaudeCode);
    let second_dispatch = attach_quota_dispatch(&conn, &second, AgentType::ClaudeCode);
    escalate_execution_for_dispatch_quota(&conn, &first_dispatch, "ClaudeCode", None).unwrap();
    escalate_execution_for_dispatch_quota(&conn, &second_dispatch, "ClaudeCode", None).unwrap();
    assert!(provider_has_open_quota_exhaustion(&conn, "ClaudeCode", None).unwrap());
    // Excluding one of the two is not enough — the other still blocks.
    assert!(provider_has_open_quota_exhaustion(&conn, "ClaudeCode", Some(&first)).unwrap());
    assert!(provider_has_open_quota_exhaustion(&conn, "ClaudeCode", Some(&second)).unwrap());

    assert!(rearm_provider_quota(&conn, "ClaudeCode", "outage-over", "human", None).unwrap());
    assert!(!provider_has_open_quota_exhaustion(&conn, "ClaudeCode", None).unwrap());
    assert_eq!(
        get_task_execution(&conn, &second).unwrap().unwrap().status,
        TaskExecutionStatus::Escalated
    );

    // The next real failure is a newer generation than the acknowledgement.
    escalate_execution_for_dispatch_quota(&conn, &first_dispatch, "ClaudeCode", None).unwrap();
    assert!(provider_has_open_quota_exhaustion(&conn, "ClaudeCode", None).unwrap());
}

#[test]
fn only_the_provider_that_stopped_an_escalated_execution_counts_as_a_quota_retry() {
    let conn = setup();
    let quota = launch_working_execution_for(&conn, "t-retry-quota", 1242, "Codex");
    let timeout = launch_working_execution_for(&conn, "t-retry-timeout", 1243, "Codex");
    let working = launch_working_execution_for(&conn, "t-retry-working", 1244, "Codex");
    escalate_with_reason(&conn, &quota, "quota_exhausted:Codex");
    escalate_with_reason(&conn, &timeout, "activity_timeout");

    assert!(is_quota_retry_on_same_provider(&conn, &quota, "Codex").unwrap());
    assert!(!is_quota_retry_on_same_provider(&conn, &quota, "ClaudeCode").unwrap());
    assert!(!is_quota_retry_on_same_provider(&conn, &timeout, "Codex").unwrap());
    assert!(!is_quota_retry_on_same_provider(&conn, &working, "Codex").unwrap());
    assert!(!is_quota_retry_on_same_provider(&conn, "unknown-exec", "Codex").unwrap());
}

#[test]
fn a_rearm_inside_a_rolled_back_transaction_leaves_the_provider_blocked() {
    // The reassignment re-arms inside its own transaction: if the handoff
    // fails, the provider must be exactly as blocked as before.
    let conn = setup();
    let exec_id = launch_working_execution_for(&conn, "t-rearm-rollback", 1245, "Codex");
    escalate_with_reason(&conn, &exec_id, "quota_exhausted:Codex");

    let transaction = conn.unchecked_transaction().unwrap();
    assert!(rearm_provider_quota(&transaction, "Codex", "in-flight", "human", None).unwrap());
    assert!(!provider_has_open_quota_exhaustion(&transaction, "Codex", None).unwrap());
    drop(transaction);

    assert!(provider_has_open_quota_exhaustion(&conn, "Codex", None).unwrap());
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM provider_quota_rearm_events",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

#[test]
fn an_announced_reset_is_kept_for_the_outage_and_dropped_once_it_has_passed() {
    let conn = setup();
    let stamp = |at: chrono::DateTime<Utc>| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let dispatches = ["t-reset-1", "t-reset-2", "t-reset-3", "t-reset-4"]
        .iter()
        .enumerate()
        .map(|(offset, task)| {
            let exec =
                launch_working_execution_for(&conn, task, 1250 + offset as i64, "ClaudeCode");
            attach_quota_dispatch(&conn, &exec, AgentType::ClaudeCode)
        })
        .collect::<Vec<_>>();
    let escalate = |dispatch: &str, reset: Option<chrono::DateTime<Utc>>| {
        escalate_execution_for_dispatch_quota(&conn, dispatch, "ClaudeCode", reset).unwrap();
        provider_quota_reset_at(&conn, "ClaudeCode").unwrap()
    };
    assert_eq!(provider_quota_reset_at(&conn, "ClaudeCode").unwrap(), None);

    let soon = Utc::now() + chrono::Duration::hours(2);
    assert_eq!(escalate(&dispatches[0], Some(soon)), Some(stamp(soon)));
    // The same outage escalating a second execution whose refusal named no
    // time keeps the announcement that is still ahead of us.
    assert_eq!(escalate(&dispatches[1], None), Some(stamp(soon)));
    // A refusal that names a time replaces it.
    let later = Utc::now() + chrono::Duration::hours(5);
    assert_eq!(escalate(&dispatches[2], Some(later)), Some(stamp(later)));
    // Once the announced instant has passed, the outage it described is over.
    conn.execute(
        "UPDATE provider_quota_generations SET reset_at = ?1 WHERE provider = 'ClaudeCode'",
        [stamp(Utc::now() - chrono::Duration::hours(1))],
    )
    .unwrap();
    assert_eq!(escalate(&dispatches[3], None), None);
}

// ── KT-1564 — a quota refusal expires at the reset its provider announced.

#[test]
fn a_quota_escalation_stops_blocking_once_the_announced_reset_has_passed() {
    let conn = setup();
    let stamp = |at: chrono::DateTime<Utc>| at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    let exec = launch_working_execution_for(&conn, "t-kt1564-expiry", 1260, "ClaudeCode");
    let dispatch = attach_quota_dispatch(&conn, &exec, AgentType::ClaudeCode);
    let reset = Utc::now() + chrono::Duration::hours(2);
    escalate_execution_for_dispatch_quota(&conn, &dispatch, "ClaudeCode", Some(reset)).unwrap();

    assert!(provider_has_open_quota_exhaustion(&conn, "ClaudeCode", None).unwrap());
    assert!(
        executions_past_quota_reset(&conn, Utc::now())
            .unwrap()
            .is_empty(),
        "nothing is handed back before the announced instant"
    );

    let after = reset + chrono::Duration::minutes(1);
    assert!(!provider_has_open_quota_exhaustion_at(&conn, "ClaudeCode", None, after).unwrap());
    assert_eq!(
        executions_past_quota_reset(&conn, after).unwrap(),
        vec![exec.clone()]
    );
    // The row itself is untouched: only the sweep or a human closes it.
    assert_eq!(
        get_task_execution(&conn, &exec).unwrap().unwrap().status,
        TaskExecutionStatus::Escalated
    );
    // A passed instant behaves the same through the live clock.
    conn.execute(
        "UPDATE provider_quota_generations SET reset_at = ?1 WHERE provider = 'ClaudeCode'",
        [stamp(Utc::now() - chrono::Duration::seconds(5))],
    )
    .unwrap();
    assert!(!provider_has_open_quota_exhaustion(&conn, "ClaudeCode", None).unwrap());
}

#[test]
fn a_refusal_that_announced_no_reset_never_expires_on_its_own() {
    let conn = setup();
    let exec = launch_working_execution_for(&conn, "t-kt1564-unannounced", 1261, "ClaudeCode");
    let dispatch = attach_quota_dispatch(&conn, &exec, AgentType::ClaudeCode);
    escalate_execution_for_dispatch_quota(&conn, &dispatch, "ClaudeCode", None).unwrap();

    let far = Utc::now() + chrono::Duration::days(400);
    assert!(provider_has_open_quota_exhaustion_at(&conn, "ClaudeCode", None, far).unwrap());
    assert!(executions_past_quota_reset(&conn, far).unwrap().is_empty());
}

#[test]
fn only_the_execution_still_on_the_refused_provider_is_due() {
    let conn = setup();
    let on_claude = launch_working_execution_for(&conn, "t-kt1564-claude", 1262, "ClaudeCode");
    let on_codex = launch_working_execution_for(&conn, "t-kt1564-codex", 1263, "Codex");
    let dispatch = attach_quota_dispatch(&conn, &on_claude, AgentType::ClaudeCode);
    let reset = Utc::now() - chrono::Duration::minutes(1);
    escalate_execution_for_dispatch_quota(&conn, &dispatch, "ClaudeCode", Some(reset)).unwrap();
    // Escalated by something else than a quota: never returned by a quota reset.
    escalate_with_reason(&conn, &on_codex, "activity_timeout");

    assert_eq!(
        executions_past_quota_reset(&conn, Utc::now()).unwrap(),
        vec![on_claude]
    );
}

#[test]
fn same_rearm_key_is_independent_per_provider() {
    let conn = setup();
    assert!(
        rearm_provider_quota(&conn, "Codex", "shared-click", "human", Some("operator")).unwrap()
    );
    assert!(rearm_provider_quota(
        &conn,
        "ClaudeCode",
        "shared-click",
        "human",
        Some("operator")
    )
    .unwrap());
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM provider_quota_rearm_events",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        2,
    );
}

#[test]
fn campaign_candidates_preserve_plan_order_and_explain_every_refusal() {
    let conn = setup();
    seed_plan_task(&conn, "t-first", 1001, 0, "active");
    seed_plan_task(&conn, "t-second", 1002, 1, "active");
    seed_plan_task(&conn, "t-later", 1003, 0, "later");
    let run = campaign(&conn, 1, 1);

    let initial = campaign_task_candidates(&conn, &run.id, None).unwrap();
    assert!(
        initial[0].launchable,
        "the first valid plan task owns the slot"
    );
    assert!(!initial[1].launchable);
    assert_eq!(initial[1].reasons[0].code, "plan_order");
    assert!(!initial[2].launchable);
    assert!(initial[2]
        .reasons
        .iter()
        .any(|reason| reason.code == "later"));

    let selection = run.default_worker.clone().unwrap();
    let mut input = LaunchSingleTaskInput::new("t-first", DISC);
    input.project_id = Some("p1".into());
    input.worker_target_kind = Some(selection.target.kind);
    input.worker_agent_type = Some(agent_type_to_db(&selection.target.agent_type));
    input.worker_model = selection.model.clone();
    input.worker_profile_id = selection.profile_id.clone();
    let launched =
        launch_task_in_run(&conn, &run.id, &input, &selection, &backend_actor()).unwrap();
    assert_eq!(launched.execution.worker_model.as_deref(), Some("gpt-test"));
    assert_eq!(
        launched.execution.worker_profile_id.as_deref(),
        Some("profile-test")
    );

    let capped = campaign_task_candidates(&conn, &run.id, None).unwrap();
    let second = capped
        .iter()
        .find(|item| item.task.id == "t-second")
        .unwrap();
    assert!(!second.launchable);
    assert!(second
        .reasons
        .iter()
        .any(|reason| reason.code == "concurrency_limit"));
}

#[test]
fn cli_campaign_limit_is_cross_run_within_the_principal_room() {
    let conn = setup();
    seed_session(&conn, 77, "Codex", "cli-77");
    seed_plan_task(&conn, "t-cli-a", 1011, 0, "active");
    seed_plan_task(&conn, "t-cli-b", 1012, 1, "active");
    let run_a = campaign(&conn, 2, 1);
    let run_b = campaign(&conn, 2, 1);
    let selection = CampaignWorkerSelection {
        target: MessageTarget::cli(AgentType::Codex, 77),
        model: None,
        profile_id: None,
    };
    let mut first = LaunchSingleTaskInput::new("t-cli-a", DISC);
    first.project_id = Some("p1".into());
    first.worker_target_kind = Some(MessageTargetKind::Cli);
    first.worker_cli_session_id = Some(77);
    first.worker_agent_type = Some("Codex".into());
    launch_task_in_run(&conn, &run_a.id, &first, &selection, &backend_actor()).unwrap();

    let candidates = campaign_task_candidates(&conn, &run_b.id, Some(&selection)).unwrap();
    let second = candidates
        .iter()
        .find(|item| item.task.id == "t-cli-b")
        .unwrap();
    assert!(!second.launchable);
    assert!(second
        .reasons
        .iter()
        .any(|reason| reason.code == "cli_concurrency_limit"));
}

#[test]
fn campaign_pause_resume_and_terminal_state_are_durable_and_audited() {
    let conn = setup();
    seed_plan_task(&conn, "t-control", 1021, 0, "active");
    let run = campaign(&conn, 1, 1);

    let paused = set_orchestration_control_state(
        &conn,
        &run.id,
        OrchestrationControlState::Paused,
        Some("operator pause"),
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(paused.control_state, OrchestrationControlState::Paused);
    assert!(campaign_task_candidates(&conn, &run.id, None)
        .unwrap()
        .iter()
        .all(|candidate| !candidate.launchable));

    let resumed = set_orchestration_control_state(
        &conn,
        &run.id,
        OrchestrationControlState::Running,
        None,
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(resumed.control_state, OrchestrationControlState::Running);
    assert!(set_orchestration_control_state(
        &conn,
        &run.id,
        OrchestrationControlState::Completed,
        Some("too early"),
        &backend_actor(),
    )
    .is_err());
    conn.execute(
        "UPDATE planning_tasks SET status = 'done' WHERE id = 't-control'",
        [],
    )
    .unwrap();
    let completed = set_orchestration_control_state(
        &conn,
        &run.id,
        OrchestrationControlState::Completed,
        Some("done"),
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        completed.control_state,
        OrchestrationControlState::Completed
    );
    assert!(set_orchestration_control_state(
        &conn,
        &run.id,
        OrchestrationControlState::Running,
        None,
        &backend_actor(),
    )
    .is_err());
    let events: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM orchestration_run_events WHERE orchestration_run_id = ?1",
            [&run.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(events, 3);
}

#[test]
fn campaign_policy_rejects_zero_limits_and_waiting_cli_is_not_human_attention() {
    let conn = setup();
    let mut invalid = OrchestrationRunInput::single_task(DISC);
    invalid.kind = OrchestrationRunKind::Campaign;
    invalid.max_concurrent_executions = 0;
    assert!(create_orchestration_run(&conn, &invalid).is_err());
    invalid.max_concurrent_executions = 1;
    invalid.timeout_secs = Some(0);
    assert!(create_orchestration_run(&conn, &invalid).is_err());

    seed_session(&conn, 78, "Codex", "cli-78");
    seed_plan_task(&conn, "t-cli-wait", 1022, 0, "active");
    let run = campaign(&conn, 2, 1);
    let selection = CampaignWorkerSelection {
        target: MessageTarget::cli(AgentType::Codex, 78),
        model: None,
        profile_id: None,
    };
    let mut input = LaunchSingleTaskInput::new("t-cli-wait", DISC);
    input.project_id = Some("p1".into());
    input.worker_target_kind = Some(MessageTargetKind::Cli);
    input.worker_cli_session_id = Some(78);
    input.worker_agent_type = Some("Codex".into());
    let execution = launch_task_in_run(&conn, &run.id, &input, &selection, &backend_actor())
        .unwrap()
        .execution;
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    block_execution(
        &conn,
        &execution.id,
        &backend_actor(),
        "waiting for the exact CLI",
        Some(BlockedReasonCode::AwaitingWorkerAcceptance),
    )
    .unwrap();
    let attention = principal_attention(&conn, &run.id).unwrap();
    assert_eq!(attention.awaiting_human, 0);
    assert_eq!(attention.active_executions, 1);
    assert!(attention
        .actions
        .iter()
        .any(|action| action.contains("wait for active")));
}

#[test]
fn escalated_campaign_holds_the_principal_and_terminal_child_notifies_parent() {
    let conn = setup();
    seed_plan_task(&conn, "t-gate", 1031, 0, "active");
    let run = campaign(&conn, 1, 1);
    let selection = run.default_worker.clone().unwrap();
    let mut input = LaunchSingleTaskInput::new("t-gate", DISC);
    input.project_id = Some("p1".into());
    input.worker_target_kind = Some(selection.target.kind);
    input.worker_agent_type = Some(agent_type_to_db(&selection.target.agent_type));
    let launched =
        launch_task_in_run(&conn, &run.id, &input, &selection, &backend_actor()).unwrap();
    assert!(transition_execution(
        &conn,
        &launched.execution.id,
        TaskExecutionStatus::Escalated,
        &backend_actor(),
        serde_json::json!({ "reason": "review budget" }),
    )
    .unwrap());
    assert_eq!(
        get_orchestration_run(&conn, &run.id)
            .unwrap()
            .unwrap()
            .control_state,
        OrchestrationControlState::AwaitingHuman
    );
    assert!(campaign_task_candidates(&conn, &run.id, None)
        .unwrap()
        .iter()
        .all(|candidate| !candidate.launchable));

    assert!(transition_execution(
        &conn,
        &launched.execution.id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({ "human_decision": "resume" }),
    )
    .unwrap());
    assert_eq!(
        get_orchestration_run(&conn, &run.id)
            .unwrap()
            .unwrap()
            .control_state,
        OrchestrationControlState::Running
    );
    assert!(transition_execution(
        &conn,
        &launched.execution.id,
        TaskExecutionStatus::Cancelled,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap());
    let notices: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE discussion_id = ?1 AND id LIKE 'orch-principal-terminal:%'",
            [DISC],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        notices, 1,
        "terminal child event wakes the principal durably"
    );

    // KT-1330 — what the orchestrator posts (campaign gate, its release, the
    // terminal) is stored with the typed kind, not left to the id-prefix
    // fallback that exists only for rows older than the column.
    let (posted, untyped): (i64, i64) = conn
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(kind IS NOT 'orchestration'), 0) FROM messages \
             WHERE discussion_id = ?1 AND id LIKE 'orch-%'",
            [DISC],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert!(posted >= 3, "gate, release and terminal were posted");
    assert_eq!(
        untyped, 0,
        "every orchestrator post carries kind=orchestration"
    );

    // KT-619 — every steering event on this path mints a card, each in the same
    // transaction as the message it attaches to. Three happened above, in this
    // order: the campaign parked on a human, the campaign resumed, and the
    // execution ended.
    let cards = crate::db::discussion_important::list(&conn, DISC, None).unwrap();
    let kinds: Vec<_> = cards.items.iter().map(|item| item.category).collect();
    assert_eq!(
        kinds,
        vec![
            crate::db::discussion_important::ImportantCategory::HumanActionRequired,
            crate::db::discussion_important::ImportantCategory::Decision,
            crate::db::discussion_important::ImportantCategory::BlockingAlert,
        ],
        "the human gate, its release, and the terminal are three distinct events"
    );

    // The gate card is the ONE that owes something. Printing "no action
    // required" on a campaign that is waiting for a person would be false in
    // the single place a reader most needs it to be true.
    let gate = &cards.items[0];
    assert!(gate.action_required.required);
    assert_eq!(gate.action_required.owner.as_deref(), Some("Humain"));
    assert!(gate.message_id.starts_with("orch-campaign-gate:"));

    // The release closes it. A gate card left standing after the decision is
    // worse than none, because it reads as current.
    assert!(!cards.items[1].action_required.required);

    let terminal = &cards.items[2];
    assert_eq!(
        terminal.author_kind,
        crate::db::discussion_important::ImportantAuthorKind::Orchestrator,
        "the server authored it; no caller was involved"
    );
    assert_eq!(
        terminal.references.execution_id.as_deref(),
        Some(launched.execution.id.as_str())
    );
    // The card is attached to the notification, not to some other message.
    assert!(terminal.message_id.starts_with("orch-principal-terminal:"));
    assert!(
        !terminal.action_required.required,
        "a terminal states what happened; it asks nothing"
    );
}

#[test]
fn failed_child_stops_campaign_until_a_human_decides() {
    let conn = setup();
    seed_plan_task(&conn, "t-failed", 1032, 0, "active");
    let run = campaign(&conn, 1, 1);
    let selection = run.default_worker.clone().unwrap();
    let mut input = LaunchSingleTaskInput::new("t-failed", DISC);
    input.project_id = Some("p1".into());
    input.worker_target_kind = Some(selection.target.kind);
    input.worker_agent_type = Some(agent_type_to_db(&selection.target.agent_type));
    let execution = launch_task_in_run(&conn, &run.id, &input, &selection, &backend_actor())
        .unwrap()
        .execution;
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Failed,
        &backend_actor(),
        serde_json::json!({ "reason": "worker crashed" }),
    )
    .unwrap();
    let stopped = get_orchestration_run(&conn, &run.id).unwrap().unwrap();
    assert_eq!(
        stopped.control_state,
        OrchestrationControlState::AwaitingHuman
    );
    assert!(campaign_task_candidates(&conn, &run.id, None)
        .unwrap()
        .iter()
        .all(|candidate| !candidate.launchable));
}

#[test]
fn task_execution_status_terminal_set() {
    use TaskExecutionStatus::*;
    for s in [Done, Failed, Cancelled] {
        assert!(s.is_terminal(), "{s:?} must be terminal");
    }
    for s in [
        Pending,
        Provisioning,
        Blocked,
        Working,
        AwaitingReview,
        Approved,
        ChangesRequested,
        Integrating,
        Validating,
        Applying,
        Escalated,
        Interrupted,
    ] {
        assert!(!s.is_terminal(), "{s:?} must not be terminal");
    }
}

#[test]
fn can_transition_matches_adr_shape() {
    use TaskExecutionStatus::*;
    // Happy path skeleton.
    assert!(Pending.can_transition_to(Provisioning));
    assert!(Provisioning.can_transition_to(Working));
    assert!(Working.can_transition_to(AwaitingReview));
    assert!(AwaitingReview.can_transition_to(Approved));
    assert!(Approved.can_transition_to(Integrating));
    assert!(Integrating.can_transition_to(Validating));
    assert!(Validating.can_transition_to(Applying));
    assert!(Applying.can_transition_to(Done));
    // Review loop + drift.
    assert!(AwaitingReview.can_transition_to(ChangesRequested));
    assert!(ChangesRequested.can_transition_to(Working));
    assert!(Applying.can_transition_to(Integrating));
    // Any non-terminal may be interrupted; a terminal one may not.
    assert!(Working.can_transition_to(Interrupted));
    assert!(!Done.can_transition_to(Interrupted));
    // ADR §3 l.278 — any non-terminal may be Escalated (budget/hard-fail), not
    // only Working/AwaitingReview/ChangesRequested.
    for s in [
        Pending,
        Provisioning,
        Blocked,
        Approved,
        Integrating,
        Validating,
        Applying,
    ] {
        assert!(s.can_transition_to(Escalated), "{s:?} must reach Escalated");
    }
    assert!(!Done.can_transition_to(Escalated));
    // An interrupted Blocked re-enters the hold (structurally).
    assert!(Interrupted.can_transition_to(Blocked));
    // The coarse Interrupted arm reaches EVERY non-terminal target — including the
    // review states the diagram's partial list used to strand (Codex counter-
    // example: an interrupted AwaitingReview was stuck outside Cancel/Escalate).
    for s in [
        Pending,
        Provisioning,
        Blocked,
        Working,
        AwaitingReview,
        Approved,
        ChangesRequested,
        Integrating,
        Validating,
        Applying,
    ] {
        assert!(
            Interrupted.can_transition_to(s),
            "Interrupted must reach {s:?}"
        );
    }
    // ...but never a terminal directly (the resume lands on a non-terminal first).
    for s in [Done, Failed] {
        assert!(
            !Interrupted.can_transition_to(s),
            "Interrupted must not reach terminal {s:?}"
        );
    }
    // Illegal shortcuts.
    assert!(!AwaitingReview.can_transition_to(Integrating));
    assert!(!Pending.can_transition_to(Working));
    assert!(!Working.can_transition_to(Done));
    // Terminal is sticky.
    assert!(!Done.can_transition_to(Working));
    assert!(!Cancelled.can_transition_to(Working));
    assert!(!Failed.can_transition_to(Working));
    // No self-loop.
    assert!(!Working.can_transition_to(Working));
}

#[test]
fn transition_matrix_locks_all_fifteen_states() {
    use TaskExecutionStatus::*;
    let all = [
        Pending,
        Provisioning,
        Blocked,
        Working,
        AwaitingReview,
        Approved,
        ChangesRequested,
        Integrating,
        Validating,
        Applying,
        Escalated,
        Interrupted,
        Done,
        Failed,
        Cancelled,
    ];
    assert_eq!(all.len(), 15, "the ADR pins exactly 15 states");
    // Every ordered pair is checked against the independent ADR transcription, so
    // any drift in either the impl or the table is caught (225 pairs).
    for &from in &all {
        for &to in &all {
            assert_eq!(
                from.can_transition_to(to),
                adr_legal(from, to),
                "matrix mismatch {from:?} -> {to:?}"
            );
        }
    }
}

#[test]
fn launch_creates_single_task_run_and_pending_execution() {
    let conn = setup();
    seed_task(&conn, "t1", 1);
    let mut input = LaunchSingleTaskInput::new("t1", DISC);
    input.validations = vec![ValidationSpec {
        command: "cargo fmt --check".into(),
        quick_exec_id: None,
        timeout_secs: Some(120),
    }];
    let out = launch_single_task(&conn, &input, &backend_actor()).unwrap();

    assert!(!out.deduplicated);
    assert_eq!(out.execution.status, TaskExecutionStatus::Pending);
    assert_eq!(out.execution.orchestration_run_id, out.run.id);
    assert_eq!(out.run.kind.as_str(), "single_task");
    assert_eq!(out.run.validations.len(), 1);
    assert_eq!(out.run.validations[0].command, "cargo fmt --check");
    assert_eq!(out.run.validations[0].timeout_secs, Some(120));

    // The 'created' event was journaled with the backend actor.
    let events = list_execution_events(&conn, &out.execution.id).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].action, "created");
    assert_eq!(events[0].actor_kind, PlanningActorKind::Backend);
    assert_eq!(events[0].to_status, Some(TaskExecutionStatus::Pending));
}

#[test]
fn launch_persists_and_resolves_the_prelocalized_worker_scope_from_the_child_room() {
    let conn = setup();
    seed_task(&conn, "t-scope", 2);
    let scope = TaskWorkerScope::PrelocalizedEdit {
        path: "backend/src/lib.rs".into(),
        start_line: 40,
        end_line: 44,
    };
    let mut input = LaunchSingleTaskInput::new("t-scope", DISC);
    input.worker_scope = Some(scope.clone());
    input.worker_dod_ids = Some(vec!["dod-a".into(), "dod-b".into()]);
    let out = launch_single_task(&conn, &input, &backend_actor()).unwrap();
    assert_eq!(out.execution.worker_scope, Some(scope.clone()));
    assert_eq!(
        out.execution.worker_dod_ids,
        Some(vec!["dod-a".into(), "dod-b".into()])
    );

    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) \
         VALUES ('d-scope-worker', 'Scoped worker', '2026-01-01T00:00:00Z', \
                 '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    set_execution_sub_discussion(&conn, &out.execution.id, "d-scope-worker").unwrap();
    let resolved = get_execution_for_sub_discussion(&conn, "d-scope-worker")
        .unwrap()
        .expect("child room resolves its execution");
    assert_eq!(resolved.worker_scope, Some(scope));
    assert_eq!(
        resolved.worker_dod_ids,
        Some(vec!["dod-a".into(), "dod-b".into()])
    );
}

#[test]
fn launch_is_idempotent_on_key() {
    let conn = setup();
    seed_task(&conn, "t1", 1);
    let mut input = LaunchSingleTaskInput::new("t1", DISC);
    input.idempotency_key = Some("launch-k".into());

    let first = launch_single_task(&conn, &input, &backend_actor()).unwrap();
    let second = launch_single_task(&conn, &input, &backend_actor()).unwrap();

    assert!(!first.deduplicated);
    assert!(second.deduplicated);
    assert_eq!(first.execution.id, second.execution.id);
    assert_eq!(first.run.id, second.run.id);

    let run_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM orchestration_runs", [], |r| r.get(0))
        .unwrap();
    let exec_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM task_executions", [], |r| r.get(0))
        .unwrap();
    assert_eq!(run_count, 1, "no duplicate run on idempotent replay");
    assert_eq!(exec_count, 1, "no duplicate execution on idempotent replay");
}

#[test]
fn one_active_execution_per_task_is_enforced() {
    let conn = setup();
    seed_task(&conn, "t1", 1);
    let first = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    )
    .unwrap();

    // A second *active* launch (different/no key) is refused by the partial
    // unique index; the failed savepoint leaves no orphan run.
    let second = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    );
    assert!(second.is_err(), "a second active execution must be refused");
    let run_count: i64 = conn
        .query_row("SELECT COUNT(*) FROM orchestration_runs", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        run_count, 1,
        "the refused launch must not leave an orphan run"
    );

    // Once the first is terminal, a fresh execution is allowed.
    assert!(transition_execution(
        &conn,
        &first.execution.id,
        TaskExecutionStatus::Cancelled,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap());
    assert!(get_active_execution_for_task(&conn, "t1")
        .unwrap()
        .is_none());
    let third = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    );
    assert!(
        third.is_ok(),
        "a new execution is allowed after the previous one ends"
    );
}

#[test]
fn transition_guards_illegal_and_journals_legal() {
    let conn = setup();
    seed_task(&conn, "t1", 1);
    let out = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    )
    .unwrap();
    let id = out.execution.id;

    // Illegal shortcut → Err, status unchanged.
    assert!(transition_execution(
        &conn,
        &id,
        TaskExecutionStatus::Done,
        &backend_actor(),
        serde_json::json!({}),
    )
    .is_err());
    assert_eq!(
        get_task_execution(&conn, &id).unwrap().unwrap().status,
        TaskExecutionStatus::Pending
    );

    // Legal transition → Ok(true), status moved, event recorded.
    assert!(transition_execution(
        &conn,
        &id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({"note": "claimed"}),
    )
    .unwrap());
    assert_eq!(
        get_task_execution(&conn, &id).unwrap().unwrap().status,
        TaskExecutionStatus::Provisioning
    );
    let events = list_execution_events(&conn, &id).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.action, "transition");
    assert_eq!(last.from_status, Some(TaskExecutionStatus::Pending));
    assert_eq!(last.to_status, Some(TaskExecutionStatus::Provisioning));
}

#[test]
fn terminal_is_sticky_and_sets_finished_at() {
    let conn = setup();
    seed_task(&conn, "t1", 1);
    let out = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    )
    .unwrap();
    let id = out.execution.id;

    assert!(transition_execution(
        &conn,
        &id,
        TaskExecutionStatus::Cancelled,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap());
    let exec = get_task_execution(&conn, &id).unwrap().unwrap();
    assert_eq!(exec.status, TaskExecutionStatus::Cancelled);
    assert!(
        exec.finished_at.is_some(),
        "terminal must stamp finished_at"
    );

    // Any further transition out of a terminal state is a contract violation.
    assert!(transition_execution(
        &conn,
        &id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({}),
    )
    .is_err());
}

#[test]
fn claim_status_is_a_compare_and_swap() {
    let conn = setup();
    seed_task(&conn, "t1", 1);
    let out = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    )
    .unwrap();
    let id = out.execution.id;
    let now = "2026-01-02T00:00:00Z";

    // First claim from the real status succeeds; a second claim from the now
    // stale status fails (the row already moved).
    assert!(run_state::claim_status(
        &conn,
        "task_executions",
        &id,
        "Pending",
        "Provisioning",
        now
    )
    .unwrap());
    assert!(
        !run_state::claim_status(&conn, "task_executions", &id, "Pending", "Working", now).unwrap()
    );
}

#[test]
fn reconcile_interrupts_journals_and_preserves_origin() {
    use TaskExecutionStatus::*;
    let conn = setup();
    seed_task(&conn, "t1", 1);
    seed_task(&conn, "t2", 2);

    // a: Pending (never advanced). b: Cancelled (terminal). c: Provisioning.
    // d: Working — so the interrupt origin is a non-trivial mid-flight state.
    let a = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution
    .id;
    let b = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t2", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution
    .id;
    transition_execution(
        &conn,
        &b,
        Cancelled,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    let c = launch_and_drive(&conn, "t3", 3, &[Provisioning]);
    let d = launch_and_drive(&conn, "t4", 4, &[Provisioning, Working]);

    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) \
         VALUES ('disc-reconcile-child', 'Child', 'now', 'now')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) \
         VALUES ('msg-reconcile', 'disc-reconcile-child', 'User', 'resume me', \
                 '2026-01-01T00:00:00Z', 1)",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id, \
             trigger_sort_order, dedupe_key, chain_prompt_ids_json, status, available_at, \
             created_at, updated_at) VALUES ('dispatch-reconcile', 'disc-reconcile-child', \
             'msg-reconcile', 1, 'reconcile-dedupe', '[]', 'Pending', \
             '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions SET sub_discussion_id = 'disc-reconcile-child', \
                dispatch_job_id = 'dispatch-reconcile' WHERE id = ?1",
        params![&d],
    )
    .unwrap();

    let flipped = reconcile_stale_task_executions(&conn).unwrap();
    assert!(flipped.contains(&a));
    assert!(flipped.contains(&c));
    assert!(flipped.contains(&d));
    assert!(
        !flipped.contains(&b),
        "a terminal row must not be reconciled"
    );

    // Non-destructive + journaled (DoD-3): each flipped row is Interrupted, records
    // its exact origin for the §4bis resume, and carries a System-attributed event
    // `from → Interrupted` — never a bulk UPDATE that erases both.
    for (id, origin) in [(&a, Pending), (&c, Provisioning), (&d, Working)] {
        let exec = get_task_execution(&conn, id).unwrap().unwrap();
        assert_eq!(exec.status, Interrupted, "row must land in Interrupted");
        assert_eq!(
            exec.interrupted_from_status,
            Some(origin),
            "origin preserved for deterministic resume"
        );
        let last = list_execution_events(&conn, id)
            .unwrap()
            .into_iter()
            .last()
            .unwrap();
        assert_eq!(last.to_status, Some(Interrupted));
        assert_eq!(
            last.from_status,
            Some(origin),
            "the journaled event keeps the origin"
        );
        assert_eq!(
            last.actor_kind,
            PlanningActorKind::System,
            "boot reconcile is attributed to System, not a spoofable chat identity"
        );
    }
    assert_eq!(
        get_task_execution(&conn, &b).unwrap().unwrap().status,
        Cancelled,
        "a terminal row is untouched"
    );
    let dispatch_status: String = conn
        .query_row(
            "SELECT status FROM agent_dispatch_jobs WHERE id = 'dispatch-reconcile'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        dispatch_status, "Cancelled",
        "boot reconciliation quiesces a recovered response before classification"
    );
}

#[test]
fn blocked_resume_honours_origin_checkpoint() {
    use TaskExecutionStatus::*;
    let conn = setup();

    // Origin = Provisioning: Provisioning → Blocked. The resume is legal ONLY back
    // to Provisioning; Applying is refused even though it is structurally allowed.
    let a = launch_and_drive(&conn, "t1", 1, &[Provisioning, Blocked]);
    assert_eq!(
        get_task_execution(&conn, &a)
            .unwrap()
            .unwrap()
            .blocked_from_status,
        Some(Provisioning)
    );
    assert!(
        transition_execution(&conn, &a, Applying, &backend_actor(), serde_json::json!({})).is_err(),
        "a Provisioning-origin Blocked must not resume Applying"
    );
    assert!(transition_execution(
        &conn,
        &a,
        Provisioning,
        &backend_actor(),
        serde_json::json!({})
    )
    .unwrap());
    // Checkpoint consumed once resumed out of the hold.
    assert_eq!(
        get_task_execution(&conn, &a)
            .unwrap()
            .unwrap()
            .blocked_from_status,
        None
    );

    // Origin = Applying (§4bis dirty target): the mirror case — resume ONLY to
    // Applying, never Provisioning.
    let b = launch_and_drive(
        &conn,
        "t2",
        2,
        &[
            Provisioning,
            Working,
            AwaitingReview,
            Approved,
            Integrating,
            Validating,
            Applying,
            Blocked,
        ],
    );
    assert_eq!(
        get_task_execution(&conn, &b)
            .unwrap()
            .unwrap()
            .blocked_from_status,
        Some(Applying)
    );
    assert!(
        transition_execution(
            &conn,
            &b,
            Provisioning,
            &backend_actor(),
            serde_json::json!({})
        )
        .is_err(),
        "an Applying-origin Blocked must not resume Provisioning"
    );
    assert!(
        transition_execution(&conn, &b, Applying, &backend_actor(), serde_json::json!({})).unwrap()
    );
}

#[test]
fn interrupted_resume_honours_origin_checkpoint() {
    use TaskExecutionStatus::*;
    let conn = setup();

    // Origin = Provisioning: interrupt then resume. Only Provisioning is legal;
    // Applying is refused (a Provisioning interrupt cannot jump into the saga).
    let a = launch_and_drive(&conn, "t1", 1, &[Provisioning, Interrupted]);
    assert_eq!(
        get_task_execution(&conn, &a)
            .unwrap()
            .unwrap()
            .interrupted_from_status,
        Some(Provisioning)
    );
    assert!(
        transition_execution(&conn, &a, Applying, &backend_actor(), serde_json::json!({})).is_err(),
        "a Provisioning interrupt must not resume Applying"
    );
    assert!(transition_execution(
        &conn,
        &a,
        Provisioning,
        &backend_actor(),
        serde_json::json!({})
    )
    .unwrap());
    assert_eq!(
        get_task_execution(&conn, &a)
            .unwrap()
            .unwrap()
            .interrupted_from_status,
        None
    );

    // Origin = Applying: the saga may replay Applying or redirect to Integrating
    // on drift — both are reachable from the Applying origin.
    let b = launch_and_drive(
        &conn,
        "t2",
        2,
        &[
            Provisioning,
            Working,
            AwaitingReview,
            Approved,
            Integrating,
            Validating,
            Applying,
            Interrupted,
        ],
    );
    assert_eq!(
        get_task_execution(&conn, &b)
            .unwrap()
            .unwrap()
            .interrupted_from_status,
        Some(Applying)
    );
    assert!(transition_execution(
        &conn,
        &b,
        Integrating,
        &backend_actor(),
        serde_json::json!({})
    )
    .unwrap());

    // Chain Applying → Blocked → Interrupted: the interrupt cannot see through the
    // block to Applying; it re-enters Blocked (keeping the Applying deblock
    // target), and only then does the deblock reach Applying.
    let c = launch_and_drive(
        &conn,
        "t3",
        3,
        &[
            Provisioning,
            Working,
            AwaitingReview,
            Approved,
            Integrating,
            Validating,
            Applying,
            Blocked,
            Interrupted,
        ],
    );
    assert!(
        transition_execution(&conn, &c, Applying, &backend_actor(), serde_json::json!({})).is_err(),
        "an interrupted Blocked must not bypass the block to Applying"
    );
    assert!(
        transition_execution(&conn, &c, Blocked, &backend_actor(), serde_json::json!({})).unwrap()
    );
    let exec = get_task_execution(&conn, &c).unwrap().unwrap();
    assert_eq!(exec.status, Blocked);
    assert_eq!(
        exec.blocked_from_status,
        Some(Applying),
        "blocked_from is preserved across the interrupt"
    );
    assert_eq!(
        exec.interrupted_from_status, None,
        "interrupted_from is cleared on resume"
    );
    assert!(
        transition_execution(&conn, &c, Applying, &backend_actor(), serde_json::json!({})).unwrap()
    );
}

#[test]
fn interrupted_resume_gate_admits_every_non_terminal_origin() {
    use TaskExecutionStatus::*;
    // For EVERY non-terminal origin: (a) it can be interrupted; (b) the coarse
    // Interrupted arm no longer pre-filters — it reaches the origin structurally;
    // (c) the checkpoint helper allows the exact return; (d) it allows a legal
    // business successor of the origin when one exists (the saga may redirect on
    // drift); (e) it refuses an unrelated target. `successor = None` marks an
    // origin whose only interrupt-resume is its exact return: a Blocked re-enters
    // its own hold and reaches its `blocked_from` target through that hold, never
    // "through" the interrupt.
    let cases: &[(
        TaskExecutionStatus,
        Option<TaskExecutionStatus>,
        TaskExecutionStatus,
    )] = &[
        (Pending, Some(Provisioning), Working),
        (Provisioning, Some(Working), AwaitingReview),
        (Blocked, None, Working),
        (Working, Some(AwaitingReview), Applying),
        (AwaitingReview, Some(Approved), Provisioning),
        (AwaitingReview, Some(ChangesRequested), Integrating),
        (Approved, Some(Integrating), Working),
        (ChangesRequested, Some(Working), Applying),
        (Integrating, Some(Validating), Pending),
        (Validating, Some(Applying), Working),
        (Applying, Some(Integrating), Pending),
        (Escalated, Some(Approved), Provisioning),
    ];
    for &(origin, successor, unrelated) in cases {
        assert!(
            origin.can_transition_to(Interrupted),
            "{origin:?} must be interruptible"
        );
        assert!(
            Interrupted.can_transition_to(origin),
            "coarse gate must let Interrupted reach {origin:?} (checkpoint narrows)"
        );
        assert!(
            TaskExecutionStatus::interrupted_resume_allowed(origin, origin),
            "exact resume to {origin:?} must be allowed"
        );
        if let Some(s) = successor {
            assert!(
                TaskExecutionStatus::interrupted_resume_allowed(origin, s),
                "{origin:?} interrupt must be able to resume successor {s:?}"
            );
        }
        assert!(
            !TaskExecutionStatus::interrupted_resume_allowed(origin, unrelated),
            "{origin:?} interrupt must NOT resume unrelated {unrelated:?}"
        );
    }
}

#[test]
fn interrupted_review_state_resumes_and_decides() {
    use TaskExecutionStatus::*;
    let conn = setup();

    // The exact Codex counter-example: an AwaitingReview execution is interrupted
    // by a backend restart. Before the coarse-gate fix, `Interrupted → AwaitingReview`
    // (and → Approved / → ChangesRequested) was rejected by `can_transition_to`
    // BEFORE the checkpoint guard ran, stranding the row outside Cancel/Escalate.
    let id = launch_and_drive(
        &conn,
        "t1",
        1,
        &[Provisioning, Working, AwaitingReview, Interrupted],
    );
    assert_eq!(
        get_task_execution(&conn, &id)
            .unwrap()
            .unwrap()
            .interrupted_from_status,
        Some(AwaitingReview)
    );
    // Exact return to the interrupted state — now reachable end-to-end.
    assert!(
        transition_execution(
            &conn,
            &id,
            AwaitingReview,
            &backend_actor(),
            serde_json::json!({})
        )
        .unwrap(),
        "an interrupted AwaitingReview must resume its exact state"
    );
    let exec = get_task_execution(&conn, &id).unwrap().unwrap();
    assert_eq!(exec.status, AwaitingReview);
    assert_eq!(
        exec.interrupted_from_status, None,
        "checkpoint consumed on resume"
    );
    // And the review decision proceeds normally afterwards.
    assert!(transition_execution(
        &conn,
        &id,
        Approved,
        &backend_actor(),
        serde_json::json!({})
    )
    .unwrap());

    // A second row resumes STRAIGHT to a review decision (a legal successor of the
    // AwaitingReview origin): AwaitingReview → Interrupted → ChangesRequested.
    let id2 = launch_and_drive(
        &conn,
        "t2",
        2,
        &[Provisioning, Working, AwaitingReview, Interrupted],
    );
    assert!(
        transition_execution(
            &conn,
            &id2,
            ChangesRequested,
            &backend_actor(),
            serde_json::json!({})
        )
        .unwrap(),
        "an interrupted AwaitingReview may resume straight to a decision"
    );
    assert_eq!(
        get_task_execution(&conn, &id2).unwrap().unwrap().status,
        ChangesRequested
    );
    // But NOT to a target the origin could never reach (checkpoint still narrows).
    let id3 = launch_and_drive(
        &conn,
        "t3",
        3,
        &[Provisioning, Working, AwaitingReview, Interrupted],
    );
    assert!(
        transition_execution(
            &conn,
            &id3,
            Applying,
            &backend_actor(),
            serde_json::json!({})
        )
        .is_err(),
        "an interrupted AwaitingReview must not resume an unrelated Applying"
    );
}

#[test]
fn checkpoint_columns_reject_out_of_domain_values() {
    use TaskExecutionStatus::*;
    let conn = setup();
    let id = launch_and_drive(&conn, "t1", 1, &[Provisioning]);

    // blocked_from_status is constrained to the two states that can enter Blocked
    // (§3): Provisioning|Applying. A structurally-impossible origin is rejected at
    // the DB, never silently coerced to NULL by the row mapper.
    assert!(
        conn.execute(
            "UPDATE task_executions SET blocked_from_status = 'Working' WHERE id = ?1",
            params![id],
        )
        .is_err(),
        "an out-of-domain blocked_from_status must be rejected"
    );
    // interrupted_from_status admits any non-terminal-except-Interrupted; terminals,
    // Interrupted itself and bogus strings are rejected.
    for bad in ["Done", "Failed", "Cancelled", "Interrupted", "Martian"] {
        assert!(
            conn.execute(
                "UPDATE task_executions SET interrupted_from_status = ?2 WHERE id = ?1",
                params![id, bad],
            )
            .is_err(),
            "interrupted_from_status must reject {bad}"
        );
    }
    // Valid values are accepted.
    conn.execute(
        "UPDATE task_executions SET blocked_from_status = 'Applying' WHERE id = ?1",
        params![id],
    )
    .expect("a valid blocked_from_status is accepted");
    conn.execute(
        "UPDATE task_executions SET interrupted_from_status = 'AwaitingReview' WHERE id = ?1",
        params![id],
    )
    .expect("a valid interrupted_from_status is accepted");
}

#[test]
fn parse_checkpoint_is_strict() {
    use TaskExecutionStatus::*;
    // NULL → None; a valid state → Some; an INVALID string → hard error (never a
    // silent None, which would erase a resume target the §4bis saga depends on).
    assert_eq!(parse_checkpoint(25, None).unwrap(), None);
    assert_eq!(
        parse_checkpoint(25, Some("Applying".into())).unwrap(),
        Some(Applying)
    );
    assert!(
        parse_checkpoint(25, Some("Bogus".into())).is_err(),
        "a corrupt checkpoint must surface as an error, not vanish"
    );
}

#[test]
fn launch_response_v1_is_versioned() {
    let conn = setup();
    seed_task(&conn, "t1", 1);
    let outcome = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    )
    .unwrap();

    let resp = crate::models::LaunchTaskExecutionResponseV1::from(outcome.clone());
    assert_eq!(
        resp.schema_version,
        crate::models::ORCHESTRATION_SCHEMA_VERSION
    );
    assert_eq!(resp.execution.id, outcome.execution.id);
    assert!(!resp.deduplicated);

    // Wire contract (DoD-5): schema_version is present and the whole shape
    // round-trips through serde, so KT-318 can expose it unchanged.
    let json = serde_json::to_value(&resp).unwrap();
    assert_eq!(
        json["schema_version"],
        crate::models::ORCHESTRATION_SCHEMA_VERSION
    );
    let back: crate::models::LaunchTaskExecutionResponseV1 = serde_json::from_value(json).unwrap();
    assert_eq!(back.execution.status, TaskExecutionStatus::Pending);
}

#[test]
fn saga_resume_action_covers_the_reconciliation_table() {
    use TaskExecutionStatus::*;
    let target = Some("aaa");
    let merge = Some("bbb");

    // 1. Integrating, candidate not built → rebuild.
    assert_eq!(
        saga_resume_action(Integrating, target, None, None, target, false),
        SagaResumeAction::RebuildCandidate
    );
    // 2. Validating, candidate valid, tip == anchor → re-run validations.
    assert_eq!(
        saga_resume_action(Validating, target, merge, None, target, false),
        SagaResumeAction::RunValidations
    );
    // 3. Validating, parent drifted → rebuild.
    assert_eq!(
        saga_resume_action(Validating, target, merge, None, Some("zzz"), false),
        SagaResumeAction::RebuildCandidate
    );
    // 4. Applying, apply not done, tip == anchor, clean → apply.
    assert_eq!(
        saga_resume_action(Applying, target, merge, None, target, false),
        SagaResumeAction::ApplyFastForward
    );
    // 5. Applying, tip == anchor, dirty → block.
    assert_eq!(
        saga_resume_action(Applying, target, merge, None, target, true),
        SagaResumeAction::BlockDirtyTarget
    );
    // 6. Applying, tip already == candidate (apply landed, close pending) → close.
    assert_eq!(
        saga_resume_action(Applying, target, merge, None, merge, false),
        SagaResumeAction::IdempotentClose
    );
    // 7. Done, tip == integrated → no-op.
    assert_eq!(
        saga_resume_action(Done, target, merge, Some("ccc"), Some("ccc"), false),
        SagaResumeAction::NoOp
    );

    // Missing Git truth and a missing persisted anchor are two unknowns, not
    // proof that the parent is still at the anchor. No Git action is allowed.
    assert_eq!(
        saga_resume_action(Integrating, None, merge, None, None, false),
        SagaResumeAction::RebuildCandidate
    );
    assert_eq!(
        saga_resume_action(Validating, None, merge, None, None, false),
        SagaResumeAction::RebuildCandidate
    );
    assert_eq!(
        saga_resume_action(Applying, None, merge, None, None, false),
        SagaResumeAction::RebuildCandidate
    );
}

#[test]
fn lineage_query_resolves_the_whole_chain() {
    let conn = setup();
    seed_task(&conn, "t1", 42);
    // A managed child workspace linked to the execution.
    conn.execute(
        "INSERT INTO discussion_workspaces \
         (id, disc_id, project_id, branch, canonical_path, ownership, state, created_at, updated_at) \
         VALUES ('ws1', ?1, 'p1', 'kronn/task/KT-42', '/repo/child', 'managed', 'attached', \
                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        params![DISC],
    )
    .unwrap();

    let out = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions SET workspace_id = 'ws1' WHERE id = ?1",
        params![out.execution.id],
    )
    .unwrap();

    let lineage = get_execution_lineage(&conn, &out.execution.id)
        .unwrap()
        .unwrap();
    assert_eq!(lineage.task_reference, "KT-42");
    assert_eq!(lineage.parent_discussion_id, DISC);
    assert_eq!(lineage.orchestration_run_kind.as_str(), "single_task");
    assert_eq!(
        lineage.workspace_canonical_path.as_deref(),
        Some("/repo/child")
    );
}

#[test]
fn validation_run_verdict_and_quick_exec_provenance() {
    let conn = setup();
    seed_task(&conn, "t1", 1);
    let out = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    )
    .unwrap();
    let id = out.execution.id;

    // Ad-hoc validation, exit 0 → passes.
    let ok = record_validation_run(
        &conn,
        &id,
        Some("bbb"),
        &ValidationSpec {
            command: "cargo test".into(),
            quick_exec_id: None,
            timeout_secs: Some(600),
        },
        Some(0),
        Some(1200),
        Some("ok"),
    )
    .unwrap();
    assert!(ok.passed());

    // A NULL exit code (process died) is NEVER a pass.
    let died = record_validation_run(
        &conn,
        &id,
        Some("bbb"),
        &ValidationSpec {
            command: "flaky".into(),
            quick_exec_id: None,
            timeout_secs: None,
        },
        None,
        None,
        None,
    )
    .unwrap();
    assert!(!died.passed());

    // Provenance: a validation sourced from a saved Quick Exec.
    conn.execute(
        "INSERT INTO quick_execs (id, name, command, created_at, updated_at) \
         VALUES ('qe1', 'QE', 'echo', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    let sourced = record_validation_run(
        &conn,
        &id,
        Some("bbb"),
        &ValidationSpec {
            command: "echo".into(),
            quick_exec_id: Some("qe1".into()),
            timeout_secs: None,
        },
        Some(1),
        Some(5),
        Some("boom"),
    )
    .unwrap();
    assert!(!sourced.passed());
    assert_eq!(sourced.quick_exec_id.as_deref(), Some("qe1"));

    let all = list_validation_runs(&conn, &id).unwrap();
    assert_eq!(all.len(), 3);
}

#[test]
fn planning_task_events_accept_backend_actor_after_widening() {
    let conn = setup();
    seed_task(&conn, "t1", 1);
    // The widened CHECK now admits backend/system actors.
    conn.execute(
        "INSERT INTO planning_task_events \
         (id, task_id, action, actor_kind, actor_id, changes_json, created_at) \
         VALUES ('e-backend', 't1', 'closed', 'backend', 'orchestrator', '{}', '2026-01-02T00:00:00Z')",
        [],
    )
    .expect("backend actor must be accepted after migration 127");
    // An unknown actor kind is still rejected.
    let bad = conn.execute(
        "INSERT INTO planning_task_events \
         (id, task_id, action, actor_kind, changes_json, created_at) \
         VALUES ('e-bad', 't1', 'x', 'martian', '{}', '2026-01-02T00:00:00Z')",
        [],
    );
    assert!(bad.is_err(), "an unknown actor kind must still be rejected");
}

// ─── KT-318 socle: worker identity contract + attempt_no ──────────────────────

#[test]
fn every_worker_provider_db_name_round_trips_without_custom_fallback() {
    for agent in [
        AgentType::ClaudeCode,
        AgentType::Codex,
        AgentType::OpenCode,
        AgentType::Vibe,
        AgentType::GeminiCli,
        AgentType::Kiro,
        AgentType::CopilotCli,
        AgentType::Ollama,
        AgentType::LiteLlm,
        AgentType::Nvidia,
        AgentType::Custom,
    ] {
        let stored = agent_type_to_db(&agent);
        assert_eq!(agent_type_from_db(&stored).unwrap(), agent, "{stored}");
    }
    assert!(agent_type_from_db("unrecognised-provider").is_err());
}

#[test]
fn opencode_worker_launch_reload_and_replay_keep_one_native_execution() {
    let conn = setup();
    seed_task(&conn, "t-opencode", 1);
    let mut input = LaunchSingleTaskInput::new("t-opencode", DISC);
    input.worker_target_kind = Some(MessageTargetKind::Agent);
    input.worker_agent_type = Some(agent_type_to_db(&AgentType::OpenCode));
    input.idempotency_key = Some("opencode-launch".into());

    let first = launch_single_task(&conn, &input, &backend_actor()).unwrap();
    let loaded = get_task_execution(&conn, &first.execution.id)
        .unwrap()
        .unwrap();
    let active = get_active_execution_for_task(&conn, "t-opencode")
        .unwrap()
        .unwrap();
    let replay = launch_single_task(&conn, &input, &backend_actor()).unwrap();

    assert_eq!(loaded.worker_agent_type.as_deref(), Some("OpenCode"));
    assert_eq!(loaded.worker_target_kind, Some(MessageTargetKind::Agent));
    assert_eq!(loaded.worker_cli_session_id, None);
    assert_eq!(loaded.worker_connection_id, None);
    assert_eq!(loaded.id, active.id);
    assert_eq!(loaded.id, replay.execution.id);
    assert_eq!(first.run.id, replay.run.id);
    assert!(!first.deduplicated);
    assert!(replay.deduplicated);
    let counts: (i64, i64) = conn.query_row(
        "SELECT (SELECT COUNT(*) FROM orchestration_runs), (SELECT COUNT(*) FROM task_executions)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    ).unwrap();
    assert_eq!(counts, (1, 1));
}

#[test]
fn worker_identity_round_trips_all_kinds_and_two_clis_stay_distinct() {
    use MessageTargetKind::*;
    let conn = setup();
    seed_session(&conn, 11, "Codex", "codex-a");
    seed_session(&conn, 12, "Codex", "codex-b");

    // discussion_agent — native principal, no session id.
    seed_task(&conn, "t-da", 1);
    let mut da = LaunchSingleTaskInput::new("t-da", DISC);
    da.worker_target_kind = Some(DiscussionAgent);
    da.worker_agent_type = Some("ClaudeCode".into());
    let da = launch_single_task(&conn, &da, &backend_actor())
        .unwrap()
        .execution;
    assert_eq!(da.worker_target_kind, Some(DiscussionAgent));
    assert_eq!(da.worker_cli_session_id, None);
    assert_eq!(da.worker_agent_type.as_deref(), Some("ClaudeCode"));
    assert_eq!(da.attempt_no, 0, "a fresh launch is attempt 0");

    // agent — one-shot native, no session id.
    seed_task(&conn, "t-ag", 2);
    let mut ag = LaunchSingleTaskInput::new("t-ag", DISC);
    ag.worker_target_kind = Some(Agent);
    ag.worker_agent_type = Some("Codex".into());
    let ag = launch_single_task(&conn, &ag, &backend_actor())
        .unwrap()
        .execution;
    assert_eq!(ag.worker_target_kind, Some(Agent));
    assert_eq!(ag.worker_cli_session_id, None);

    // Two CLI workers of the SAME provider must remain distinct identities.
    seed_task(&conn, "t-c1", 3);
    let mut c1 = LaunchSingleTaskInput::new("t-c1", DISC);
    c1.worker_target_kind = Some(Cli);
    c1.worker_agent_type = Some("Codex".into());
    c1.worker_cli_session_id = Some(11);
    let c1 = launch_single_task(&conn, &c1, &backend_actor())
        .unwrap()
        .execution;

    seed_task(&conn, "t-c2", 4);
    let mut c2 = LaunchSingleTaskInput::new("t-c2", DISC);
    c2.worker_target_kind = Some(Cli);
    c2.worker_agent_type = Some("Codex".into());
    c2.worker_cli_session_id = Some(12);
    let c2 = launch_single_task(&conn, &c2, &backend_actor())
        .unwrap()
        .execution;

    assert_eq!(c1.worker_target_kind, Some(Cli));
    assert_eq!(c2.worker_target_kind, Some(Cli));
    assert_eq!(
        c1.worker_agent_type, c2.worker_agent_type,
        "same provider string"
    );
    assert_ne!(
        c1.worker_cli_session_id, c2.worker_cli_session_id,
        "two CLIs of the same provider are distinguished by the exact session id"
    );

    // Re-read from DB (not just the launch return) to prove persistence + the
    // strict `parse_target_kind` round-trip.
    let reread = get_task_execution(&conn, &c1.id).unwrap().unwrap();
    assert_eq!(reread.worker_target_kind, Some(Cli));
    assert_eq!(reread.worker_cli_session_id, Some(11));
    assert_eq!(reread.worker_agent_type.as_deref(), Some("Codex"));
}

#[test]
fn external_worker_connection_round_trips_and_unknown_id_is_rejected_on_reload() {
    use MessageTargetKind::Agent;
    let conn = setup();
    conn.execute(
        "INSERT INTO external_api_connections \
         (id, display_name, mention_alias, credential_slug, origin_preset) \
         VALUES ('conn-known', 'Known', 'known', 'known', 'litellm')",
        [],
    )
    .unwrap();

    seed_task(&conn, "t-connection", 1);
    let mut input = LaunchSingleTaskInput::new("t-connection", DISC);
    input.worker_target_kind = Some(Agent);
    input.worker_agent_type = Some(agent_type_to_db(&AgentType::LiteLlm));
    input.worker_connection_id = Some("conn-known".into());
    let launched = launch_single_task(&conn, &input, &backend_actor())
        .unwrap()
        .execution;
    let reread = get_task_execution(&conn, &launched.id).unwrap().unwrap();
    assert_eq!(reread.worker_target_kind, Some(Agent));
    assert_eq!(reread.worker_agent_type.as_deref(), Some("LiteLlm"));
    assert_eq!(reread.worker_connection_id.as_deref(), Some("conn-known"));

    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) \
         VALUES ('d-connection-worker', 'Connection worker', '2026-01-01T00:00:00Z', \
                 '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    set_execution_sub_discussion(&conn, &launched.id, "d-connection-worker").unwrap();

    conn.pragma_update(None, "foreign_keys", false).unwrap();
    conn.execute(
        "UPDATE task_executions SET worker_connection_id = 'conn-missing' WHERE id = ?1",
        [&launched.id],
    )
    .unwrap();
    let error = get_task_execution(&conn, &launched.id).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unknown worker connection identifier: conn-missing"),
        "unknown connection must be an explicit reload error: {error:#}"
    );

    for (path, result) in [
        (
            "worker room",
            get_execution_for_sub_discussion(&conn, "d-connection-worker"),
        ),
        (
            "active task reconnect",
            get_active_execution_for_task(&conn, "t-connection"),
        ),
        (
            "latest task reconnect",
            get_latest_execution_for_task(&conn, "t-connection"),
        ),
    ] {
        let error = result.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("unknown worker connection identifier: conn-missing"),
            "{path} must reject the unknown connection: {error:#}"
        );
    }

    let error = get_execution_lineage(&conn, &launched.id).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unknown worker connection identifier: conn-missing"),
        "lineage reload must reject the unknown connection: {error:#}"
    );
}

#[test]
fn connectionless_custom_worker_is_rejected_before_persistence() {
    use MessageTargetKind::Agent;
    let conn = setup();
    seed_task(&conn, "t-custom-connection", 1);
    let mut input = LaunchSingleTaskInput::new("t-custom-connection", DISC);
    input.worker_target_kind = Some(Agent);
    input.worker_agent_type = Some(agent_type_to_db(&AgentType::Custom));
    let error = launch_single_task(&conn, &input, &backend_actor()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("worker connection identifier is required for Custom providers"),
        "Custom must retain its connection pin before persistence: {error:#}"
    );
    let executions: i64 = conn
        .query_row("SELECT COUNT(*) FROM task_executions", [], |row| row.get(0))
        .unwrap();
    assert_eq!(executions, 0, "the refused Custom launch must roll back");
}

/// KT-2537 — a campaign worker on an OpenRouter connection was refused as an
/// « unknown external connection preset » where another Custom connection passes.
#[test]
fn an_open_router_worker_gets_the_verdict_of_any_custom_connection() {
    let conn = setup();
    seed_plan_task(&conn, "t-router", 1031, 0, "active");
    let mut input = OrchestrationRunInput::single_task(DISC);
    input.kind = OrchestrationRunKind::Campaign;
    input.project_id = Some("p1".into());
    input.target_branch = Some("main".into());
    let run = create_orchestration_run(&conn, &input).unwrap();
    let reasons = |id: &str, preset: &str| {
        conn.execute(
            "INSERT INTO external_api_connections \
             (id, display_name, mention_alias, credential_slug, origin_preset) \
             VALUES (?1, ?1, ?1, ?1, ?2)",
            params![id, preset],
        )
        .unwrap();
        let selection = CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::Custom).with_connection(id),
            model: None,
            profile_id: None,
        };
        campaign_task_candidates(&conn, &run.id, Some(&selection))
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.task.id == "t-router")
            .unwrap()
            .reasons
    };

    let other = reasons("conn-other", "other");
    assert_eq!(reasons("conn-router", "open_router"), other);
    assert!(
        other.iter().all(|reason| reason.code != "worker_policy"),
        "{other:?}"
    );
}

#[test]
fn worker_identity_check_is_all_or_nothing_and_session_fk_is_restrict() {
    let conn = setup();
    seed_session(&conn, 21, "Codex", "codex-x");
    let id = launch_and_drive(&conn, "t1", 1, &[]); // fresh Pending, no worker yet

    // A kind set without the mandatory agent_type is rejected for ALL three kinds
    // (MessageTarget.agent_type is non-optional).
    for kind in ["discussion_agent", "agent", "cli"] {
        assert!(
            conn.execute(
                "UPDATE task_executions SET worker_target_kind = ?2, \
                 worker_agent_type = NULL, worker_cli_session_id = NULL WHERE id = ?1",
                params![id, kind],
            )
            .is_err(),
            "{kind} without an agent type must be rejected"
        );
    }
    // A cli kind without an exact session id is rejected.
    assert!(
        conn.execute(
            "UPDATE task_executions SET worker_target_kind = 'cli', \
             worker_agent_type = 'Codex', worker_cli_session_id = NULL WHERE id = ?1",
            params![id],
        )
        .is_err(),
        "a cli worker without an exact session id must be rejected"
    );
    // A native kind carrying a CLI session id is rejected.
    assert!(
        conn.execute(
            "UPDATE task_executions SET worker_target_kind = 'agent', \
             worker_agent_type = 'Codex', worker_cli_session_id = 21 WHERE id = ?1",
            params![id],
        )
        .is_err(),
        "a native worker must not carry a CLI session id"
    );
    // A complete cli identity is accepted.
    conn.execute(
        "UPDATE task_executions SET worker_target_kind = 'cli', \
         worker_agent_type = 'Codex', worker_cli_session_id = 21 WHERE id = ?1",
        params![id],
    )
    .expect("a complete cli identity is accepted");

    // The session an execution worker references can no longer be deleted
    // (FK RESTRICT / NO ACTION): the audited worker identity is preserved.
    assert!(
        conn.execute("DELETE FROM discussion_sessions WHERE id = 21", [])
            .is_err(),
        "a session referenced by a worker identity must not be deletable"
    );
}

#[test]
fn parse_target_kind_is_strict() {
    use MessageTargetKind::*;
    assert_eq!(parse_target_kind(28, None).unwrap(), None);
    assert_eq!(
        parse_target_kind(28, Some("cli".into())).unwrap(),
        Some(Cli)
    );
    assert_eq!(
        parse_target_kind(28, Some("discussion_agent".into())).unwrap(),
        Some(DiscussionAgent)
    );
    assert!(
        parse_target_kind(28, Some("provider".into())).is_err(),
        "a corrupt worker_target_kind must surface as an error, not vanish"
    );
}

#[test]
fn block_execution_round_trips_the_structured_code() {
    use TaskExecutionStatus::*;
    let conn = setup();

    // A CLI-offer park carries the structured code; a native checkpoint-refused park
    // carries None. Both round-trip through the new column and the strict read, and
    // the code is stored INDEPENDENTLY of the free-text reason (KT-334 branches on it).
    let coded = launch_and_drive(&conn, "t1", 1, &[Provisioning]);
    assert!(block_execution(
        &conn,
        &coded,
        &backend_actor(),
        "worker session already committed elsewhere",
        Some(BlockedReasonCode::WorkerSessionCommittedElsewhere),
    )
    .unwrap());
    let coded_row = get_task_execution(&conn, &coded).unwrap().unwrap();
    assert_eq!(coded_row.status, Blocked);
    assert_eq!(
        coded_row.blocked_reason_code,
        Some(BlockedReasonCode::WorkerSessionCommittedElsewhere),
        "the code round-trips independently of the prose reason"
    );
    assert!(
        coded_row.blocked_reason.is_some(),
        "prose reason kept for humans"
    );
    assert!(transition_execution(
        &conn,
        &coded,
        Provisioning,
        &backend_actor(),
        serde_json::json!({ "reason": "worker_attached" })
    )
    .unwrap());
    let resumed = get_task_execution(&conn, &coded).unwrap().unwrap();
    assert_eq!(resumed.status, Provisioning);
    assert_eq!(resumed.blocked_from_status, None);
    assert_eq!(resumed.blocked_reason, None);
    assert_eq!(resumed.blocked_reason_code, None);
    let blocked_event = list_execution_events(&conn, &coded)
        .unwrap()
        .into_iter()
        .find(|event| event.to_status == Some(Blocked))
        .expect("the original Blocked transition remains auditable");
    assert_eq!(
        blocked_event.changes["code"],
        BlockedReasonCode::WorkerSessionCommittedElsewhere.as_str()
    );
    assert_eq!(
        blocked_event.changes["reason"],
        "worker session already committed elsewhere"
    );

    let uncoded = launch_and_drive(&conn, "t2", 2, &[Provisioning]);
    assert!(block_execution(
        &conn,
        &uncoded,
        &backend_actor(),
        "provisioning failed",
        None
    )
    .unwrap());
    assert_eq!(
        get_task_execution(&conn, &uncoded)
            .unwrap()
            .unwrap()
            .blocked_reason_code,
        None,
        "a native checkpoint-refused block leaves the code NULL in V1"
    );
}

#[test]
fn interrupted_block_preserves_reason_until_the_hold_is_really_resumed() {
    use TaskExecutionStatus::*;
    let conn = setup();
    let id = launch_and_drive(&conn, "t1", 1, &[Provisioning]);
    block_execution(
        &conn,
        &id,
        &backend_actor(),
        "awaiting_worker_acceptance",
        Some(BlockedReasonCode::AwaitingWorkerAcceptance),
    )
    .unwrap();

    transition_execution(
        &conn,
        &id,
        Interrupted,
        &backend_actor(),
        serde_json::json!({ "reason": "boot_reconcile" }),
    )
    .unwrap();
    let interrupted = get_task_execution(&conn, &id).unwrap().unwrap();
    assert_eq!(interrupted.status, Interrupted);
    assert_eq!(interrupted.interrupted_from_status, Some(Blocked));
    assert_eq!(interrupted.blocked_from_status, Some(Provisioning));
    assert_eq!(
        interrupted.blocked_reason.as_deref(),
        Some("awaiting_worker_acceptance")
    );
    assert_eq!(
        interrupted.blocked_reason_code,
        Some(BlockedReasonCode::AwaitingWorkerAcceptance)
    );

    transition_execution(
        &conn,
        &id,
        Blocked,
        &backend_actor(),
        serde_json::json!({ "reason": "resume_blocked_hold" }),
    )
    .unwrap();
    let blocked_again = get_task_execution(&conn, &id).unwrap().unwrap();
    assert_eq!(blocked_again.blocked_from_status, Some(Provisioning));
    assert_eq!(
        blocked_again.blocked_reason_code,
        Some(BlockedReasonCode::AwaitingWorkerAcceptance)
    );

    transition_execution(
        &conn,
        &id,
        Provisioning,
        &backend_actor(),
        serde_json::json!({ "reason": "worker_attached" }),
    )
    .unwrap();
    let resumed = get_task_execution(&conn, &id).unwrap().unwrap();
    assert_eq!(resumed.status, Provisioning);
    assert_eq!(resumed.blocked_from_status, None);
    assert_eq!(resumed.interrupted_from_status, None);
    assert_eq!(resumed.blocked_reason, None);
    assert_eq!(resumed.blocked_reason_code, None);
}

#[test]
fn parse_blocked_reason_code_is_strict() {
    use BlockedReasonCode::*;
    assert_eq!(parse_blocked_reason_code(30, None).unwrap(), None);
    assert_eq!(
        parse_blocked_reason_code(30, Some("awaiting_worker_acceptance".into())).unwrap(),
        Some(AwaitingWorkerAcceptance)
    );
    assert_eq!(
        parse_blocked_reason_code(30, Some("worker_session_committed_elsewhere".into())).unwrap(),
        Some(WorkerSessionCommittedElsewhere)
    );
    for code in [
        IntegrationTargetNotCheckedOut,
        IntegrationRefused,
        IntegrationTargetDrifted,
        LaneWaitExceeded,
    ] {
        assert_eq!(
            parse_blocked_reason_code(30, Some(code.as_str().into())).unwrap(),
            Some(code)
        );
    }
    assert!(
        parse_blocked_reason_code(30, Some("some_future_code".into())).is_err(),
        "a code outside the enum domain must surface as an error, not vanish — the \
         column has no SQL CHECK, so this strict read IS the domain guard"
    );
}

/// The four checkpoint columns of migration 127 exist so a crash mid-integration can
/// be reconciled against the real Git refs at boot. Until now nobody wrote them, so
/// `saga_resume_action` decided on NULLs — it always read "rebuild", whatever had
/// actually happened. This drives the saga step by step and checks the reader gets
/// back, at every point, the action the state really calls for.
#[test]
fn integration_checkpoints_are_readable_by_the_resume_table() {
    const TARGET: &str = "1111111111111111111111111111111111111111";
    const MERGE: &str = "2222222222222222222222222222222222222222";
    const BACKUP: &str = "refs/kronn-backup/KT-900";

    let conn = setup();
    let exec = launch_and_drive(
        &conn,
        "t-saga-write",
        900,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
            TaskExecutionStatus::AwaitingReview,
            TaskExecutionStatus::Approved,
        ],
    );
    let cols = |conn: &Connection| -> (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) {
        conn.query_row(
            "SELECT candidate_target_sha, candidate_merge_sha, integrated_sha, backup_ref \
               FROM task_executions WHERE id = ?1",
            params![exec],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap()
    };

    // Anchored, candidate not built: the parent tip is pinned but there is nothing
    // to validate yet.
    let out = commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::CandidateAnchored { target_sha: TARGET },
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        out,
        IntegrationCheckpointOutcome::Committed {
            status: TaskExecutionStatus::Integrating
        }
    );
    let (target, merge, integrated, _) = cols(&conn);
    assert_eq!(target.as_deref(), Some(TARGET));
    assert_eq!(merge, None);
    assert_eq!(
        saga_resume_action(
            TaskExecutionStatus::Integrating,
            target.as_deref(),
            merge.as_deref(),
            integrated.as_deref(),
            Some(TARGET),
            false,
        ),
        SagaResumeAction::RebuildCandidate
    );

    // Candidate built: same status, but the reader now has something to validate.
    commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::CandidateBuilt { merge_sha: MERGE },
        &backend_actor(),
    )
    .unwrap();
    let (target, merge, integrated, _) = cols(&conn);
    assert_eq!(merge.as_deref(), Some(MERGE));
    assert_eq!(
        saga_resume_action(
            TaskExecutionStatus::Integrating,
            target.as_deref(),
            merge.as_deref(),
            integrated.as_deref(),
            Some(TARGET),
            false,
        ),
        SagaResumeAction::RunValidations
    );

    commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::ValidationsStarted,
        &backend_actor(),
    )
    .unwrap();

    // Armed: the backup ref is pinned BEFORE the parent may move, and the parent is
    // still at the anchor — so the apply is a plain fast-forward.
    commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::ApplyArmed { backup_ref: BACKUP },
        &backend_actor(),
    )
    .unwrap();
    let (target, merge, integrated, backup) = cols(&conn);
    assert_eq!(backup.as_deref(), Some(BACKUP));
    assert_eq!(integrated, None);
    assert_eq!(
        saga_resume_action(
            TaskExecutionStatus::Applying,
            target.as_deref(),
            merge.as_deref(),
            integrated.as_deref(),
            Some(TARGET),
            false,
        ),
        SagaResumeAction::ApplyFastForward
    );
    // Same row, dirty parent: hold instead of applying over someone's work.
    assert_eq!(
        saga_resume_action(
            TaskExecutionStatus::Applying,
            target.as_deref(),
            merge.as_deref(),
            integrated.as_deref(),
            Some(TARGET),
            true,
        ),
        SagaResumeAction::BlockDirtyTarget
    );

    // Integrated: the parent became the candidate, and there is nothing left to redo.
    // Direct DB fixtures do not run the provisioning checkpoint that normally
    // flips the task to InProgress, so establish the real precondition here.
    conn.execute(
        "UPDATE planning_tasks SET status = 'in_progress' WHERE id = 't-saga-write'",
        [],
    )
    .unwrap();
    commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: MERGE,
        },
        &backend_actor(),
    )
    .unwrap();
    let (target, merge, integrated, _) = cols(&conn);
    assert_eq!(integrated.as_deref(), Some(MERGE));
    let task_status: String = conn
        .query_row(
            "SELECT status FROM planning_tasks WHERE id = 't-saga-write'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(task_status, "done", "task and execution finish atomically");
    assert_eq!(
        saga_resume_action(
            TaskExecutionStatus::Done,
            target.as_deref(),
            merge.as_deref(),
            integrated.as_deref(),
            Some(MERGE),
            false,
        ),
        SagaResumeAction::NoOp
    );
}

#[test]
fn integrated_checkpoint_rolls_back_when_plan_task_is_not_in_progress() {
    let conn = setup();
    let exec = launch_and_drive(
        &conn,
        "t-saga-task-race",
        902,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
            TaskExecutionStatus::AwaitingReview,
            TaskExecutionStatus::Approved,
            TaskExecutionStatus::Integrating,
            TaskExecutionStatus::Validating,
            TaskExecutionStatus::Applying,
        ],
    );
    conn.execute(
        "UPDATE task_executions SET candidate_merge_sha = \
         'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa' WHERE id = ?1",
        [&exec],
    )
    .unwrap();
    // The direct fixture intentionally leaves its task Todo, modelling a human
    // or concurrent writer moving it away from the required InProgress state.
    let outcome = commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        },
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(outcome, IntegrationCheckpointOutcome::TaskNotCompletable);
    // KT-1515 — the refusal names its cause and the fix, not the bare variant.
    let (cause, fix) = task_completion_refusal(&conn, &exec)
        .unwrap()
        .expect("a cause");
    assert!(
        cause.contains("task KT-902 is `idea`, not `in_progress`"),
        "{cause}"
    );
    assert!(fix.contains("`task_update`"), "{fix}");
    let (status, integrated): (String, Option<String>) = conn
        .query_row(
            "SELECT status, integrated_sha FROM task_executions WHERE id = ?1",
            [&exec],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(status, TaskExecutionStatus::Applying.as_str());
    assert_eq!(
        integrated, None,
        "integrated_sha rolled back with the refused task CAS"
    );
}

/// Drive a fresh execution to `Applying` with a candidate pinned and its task
/// `InProgress`, carrying `dod` items (`(id, sentence, completed)`), so the next
/// step is the `Integrated` checkpoint. Returns the execution id and its attempt.
fn applying_with_dod(
    conn: &Connection,
    task_id: &str,
    number: i64,
    dod: &[(&str, &str, bool)],
) -> (String, u32) {
    let exec = launch_and_drive(
        conn,
        task_id,
        number,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
            TaskExecutionStatus::AwaitingReview,
            TaskExecutionStatus::Approved,
            TaskExecutionStatus::Integrating,
            TaskExecutionStatus::Validating,
            TaskExecutionStatus::Applying,
        ],
    );
    for (position, (id, sentence, completed)) in dod.iter().enumerate() {
        conn.execute(
            "INSERT INTO planning_task_dod_items \
             (id, task_id, sentence, completed, position, created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            params![id, task_id, sentence, completed, position as i64],
        )
        .unwrap();
    }
    conn.execute(
        "UPDATE task_executions SET candidate_merge_sha = ?2 WHERE id = ?1",
        params![exec, INTEGRATED],
    )
    .unwrap();
    conn.execute(
        "UPDATE planning_tasks SET status = 'in_progress' WHERE id = ?1",
        [task_id],
    )
    .unwrap();
    let attempt = get_task_execution(conn, &exec).unwrap().unwrap().attempt_no;
    (exec, attempt)
}

const INTEGRATED: &str = "dddddddddddddddddddddddddddddddddddddddd";

fn dod_state(conn: &Connection, task_id: &str) -> Vec<(String, bool, Option<String>)> {
    let mut statement = conn
        .prepare(
            "SELECT id, completed, evidence FROM planning_task_dod_items \
             WHERE task_id = ?1 ORDER BY position",
        )
        .unwrap();
    statement
        .query_map([task_id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}

/// KT-1262: an approve that integrates ticks every DoD item the principal
/// verified as met and stores the evidence on the item; an item the principal
/// did not name falls back to the manifest's own met claim.
#[test]
fn an_integrating_approve_ticks_the_verified_dod_items_with_their_evidence() {
    let conn = setup();
    let (exec, attempt) = applying_with_dod(
        &conn,
        "t-dod-tick",
        904,
        &[("dod-a", "A holds", false), ("dod-b", "B holds", false)],
    );
    crate::db::worker_deliveries::upsert_delivery(
        &conn,
        &exec,
        attempt,
        "abcdef1234567",
        &serde_json::json!({
            "version": "1", "task_ref": "KT-904", "head_sha": "abcdef1234567",
            "files_touched": [], "tests": [],
            "dod_status": [
                {"dod_id": "dod-a", "met": true, "evidence": "worker says A"},
                {"dod_id": "dod-b", "met": true, "evidence": "worker says B"}
            ],
            "docs": [], "migrations": [], "risks": [], "limitations": [],
            "summary": "s"
        })
        .to_string(),
    )
    .unwrap();
    crate::db::worker_reviews::upsert_review(
        &conn,
        &exec,
        attempt,
        "approve",
        &serde_json::json!({
            "version": "1", "task_ref": "KT-904", "decision": "approve",
            "reviewed_head_sha": "abcdef1234567",
            "dod_verifications": [
                {"dod_id": "dod-a", "met": true, "evidence": "principal ran the test"}
            ]
        })
        .to_string(),
    )
    .unwrap();

    let outcome = commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: INTEGRATED,
        },
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        outcome,
        IntegrationCheckpointOutcome::Committed {
            status: TaskExecutionStatus::Done
        }
    );
    assert_eq!(
        dod_state(&conn, "t-dod-tick"),
        vec![
            (
                "dod-a".to_string(),
                true,
                Some("principal ran the test".to_string())
            ),
            ("dod-b".to_string(), true, Some("worker says B".to_string())),
        ]
    );
    let events: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM planning_task_events \
             WHERE task_id = 't-dod-tick' AND action = 'dod_updated'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(events, 2, "each tick is journalled on the task");
}

/// KT-1262: a task never reaches `done` with an unticked DoD item, unless that
/// item is a post-integration check.
#[test]
fn a_task_does_not_reach_done_with_an_unticked_dod_item_unless_it_is_post_integration() {
    let conn = setup();
    // No delivery, no review: nothing verified the item.
    let (exec, _) = applying_with_dod(&conn, "t-dod-unticked", 905, &[("dod-x", "X holds", false)]);
    let refused = commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: INTEGRATED,
        },
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(refused, IntegrationCheckpointOutcome::TaskNotCompletable);
    let (cause, fix) = task_completion_refusal(&conn, &exec)
        .unwrap()
        .expect("a cause");
    assert!(cause.contains("`dod-x` (X holds)"), "{cause}");
    assert!(fix.contains("`task_update_dod`"), "{fix}");
    let task_status: String = conn
        .query_row(
            "SELECT status FROM planning_tasks WHERE id = 't-dod-unticked'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(task_status, "in_progress");
    assert_eq!(
        get_task_execution(&conn, &exec).unwrap().unwrap().status,
        TaskExecutionStatus::Applying
    );

    // The same task shape, with the open item a KT-1254 live check
    // (`verification = 'post_integration'`): the execution lands, the item stays
    // pending and the task stays open until the principal ticks it.
    let (exec, attempt) = applying_with_dod(
        &conn,
        "t-dod-post",
        906,
        &[
            ("dod-y", "Y holds", false),
            ("dod-z", "Smoke test on main", false),
        ],
    );
    conn.execute(
        "UPDATE planning_task_dod_items SET verification = 'post_integration' WHERE id = 'dod-z'",
        [],
    )
    .unwrap();
    crate::db::worker_reviews::upsert_review(
        &conn,
        &exec,
        attempt,
        "approve",
        &serde_json::json!({
            "version": "1", "task_ref": "KT-906", "decision": "approve",
            "reviewed_head_sha": "abcdef1234567",
            "dod_verifications": [
                {"dod_id": "dod-y", "met": true, "evidence": "ran Y"},
                // Even a `met` claim made before integration never ticks a live check.
                {"dod_id": "dod-z", "met": true, "evidence": "claimed before the live check"}
            ]
        })
        .to_string(),
    )
    .unwrap();
    let landed = commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: INTEGRATED,
        },
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        landed,
        IntegrationCheckpointOutcome::Committed {
            status: TaskExecutionStatus::Done
        }
    );
    assert_eq!(
        dod_state(&conn, "t-dod-post"),
        vec![
            ("dod-y".to_string(), true, Some("ran Y".to_string())),
            ("dod-z".to_string(), false, None),
        ]
    );
    let task_status: String = conn
        .query_row(
            "SELECT status FROM planning_tasks WHERE id = 't-dod-post'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        task_status, "in_progress",
        "a pending live check keeps it open"
    );

    // The live check closes the task only once ticked with evidence.
    let tick = |evidence: Option<&str>| {
        crate::db::planning::update_dod_item(
            &conn,
            "t-dod-post",
            "dod-z",
            &crate::models::UpdatePlanningDodItemRequest {
                completed: true,
                evidence: evidence.map(str::to_string),
                actor: crate::models::PlanningActor::default(),
            },
        )
    };
    assert!(tick(None).is_err(), "a live check is never ticked bare");
    tick(Some("replayed on the integrated target: ok")).unwrap();
    assert_eq!(
        dod_state(&conn, "t-dod-post"),
        vec![
            ("dod-y".to_string(), true, Some("ran Y".to_string())),
            (
                "dod-z".to_string(),
                true,
                Some("replayed on the integrated target: ok".to_string())
            ),
        ]
    );
    let task_status: String = conn
        .query_row(
            "SELECT status FROM planning_tasks WHERE id = 't-dod-post'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(task_status, "done");
}

/// KT-1262 — what a later manual re-tick or untick does to the evidence an
/// integrating approve stored on a worker item: an untick drops it (the proof
/// went with the tick), a bare re-tick leaves the item ticked without evidence,
/// a re-tick of a ticked item keeps it, and a tick with evidence replaces it. An
/// array replace keeps it while the item stays ticked and drops it otherwise.
#[test]
fn the_evidence_an_integration_stored_follows_the_tick_of_a_worker_item() {
    let conn = setup();
    let (exec, attempt) =
        applying_with_dod(&conn, "t-dod-evidence", 907, &[("dod-e", "E holds", false)]);
    crate::db::worker_reviews::upsert_review(
        &conn,
        &exec,
        attempt,
        "approve",
        &serde_json::json!({
            "version": "1", "task_ref": "KT-907", "decision": "approve",
            "reviewed_head_sha": "abcdef1234567",
            "dod_verifications": [{"dod_id": "dod-e", "met": true, "evidence": "principal ran E"}]
        })
        .to_string(),
    )
    .unwrap();
    commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: INTEGRATED,
        },
        &backend_actor(),
    )
    .unwrap();
    let state = |conn: &Connection| dod_state(conn, "t-dod-evidence").remove(0);
    let set = |completed: bool, evidence: Option<&str>| {
        crate::db::planning::update_dod_item(
            &conn,
            "t-dod-evidence",
            "dod-e",
            &crate::models::UpdatePlanningDodItemRequest {
                completed,
                evidence: evidence.map(str::to_string),
                actor: crate::models::PlanningActor::default(),
            },
        )
        .unwrap();
    };
    let replace = |completed: bool| {
        crate::db::planning::update_task(
            &conn,
            "t-dod-evidence",
            &crate::models::UpdatePlanningTaskRequest {
                pinned: None,
                title: None,
                description: None,
                status: None,
                priority: None,
                parent_id: None,
                blocked_reason: None,
                rank: None,
                project_ids: None,
                tags: None,
                add_tags: None,
                remove_tags: None,
                add_definition_of_done: None,
                definition_of_done: Some(vec![crate::models::CreatePlanningDodItem {
                    id: Some("dod-e".into()),
                    sentence: "E holds".into(),
                    completed,
                    verification: None,
                }]),
                links: None,
                actor: crate::models::PlanningActor::default(),
            },
        )
        .unwrap();
    };
    let ticked_with = |text: &str| ("dod-e".to_string(), true, Some(text.to_string()));

    assert_eq!(state(&conn), ticked_with("principal ran E"));
    // Re-ticking a ticked item without evidence, or an array replace that keeps
    // it ticked, leaves the proof alone.
    set(true, None);
    assert_eq!(state(&conn), ticked_with("principal ran E"));
    replace(true);
    assert_eq!(state(&conn), ticked_with("principal ran E"));
    // A tick that carries evidence replaces it.
    set(true, Some("  re-verified by hand  "));
    assert_eq!(state(&conn), ticked_with("re-verified by hand"));
    // An untick drops it, by either path.
    set(false, None);
    assert_eq!(state(&conn), ("dod-e".to_string(), false, None));
    // A bare re-tick is a manual tick: ticked, no evidence invented.
    set(true, None);
    assert_eq!(state(&conn), ("dod-e".to_string(), true, None));
    set(true, Some("proof"));
    replace(false);
    assert_eq!(state(&conn), ("dod-e".to_string(), false, None));
}

#[test]
fn done_requires_the_integrated_candidate_and_every_configured_validation() {
    const MERGE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let conn = setup();
    let exec = launch_and_drive(
        &conn,
        "t-done-proof",
        903,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
            TaskExecutionStatus::AwaitingReview,
            TaskExecutionStatus::Approved,
            TaskExecutionStatus::Integrating,
            TaskExecutionStatus::Validating,
            TaskExecutionStatus::Applying,
        ],
    );
    conn.execute(
        "UPDATE planning_tasks SET status = 'in_progress' WHERE id = 't-done-proof'",
        [],
    )
    .unwrap();

    let direct = transition_execution(
        &conn,
        &exec,
        TaskExecutionStatus::Done,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap_err();
    assert!(direct.to_string().contains("candidate_merge_sha"));

    conn.execute(
        "UPDATE task_executions SET candidate_merge_sha = ?2 WHERE id = ?1",
        params![exec, MERGE],
    )
    .unwrap();
    conn.execute(
        "UPDATE orchestration_runs SET validation_json = \
         '[{\"command\":\"cargo test\",\"quick_exec_id\":null,\"timeout_secs\":600}]' \
         WHERE id = (SELECT orchestration_run_id FROM task_executions WHERE id = ?1)",
        [&exec],
    )
    .unwrap();

    let mismatched = commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: "cccccccccccccccccccccccccccccccccccccccc",
        },
        &backend_actor(),
    )
    .unwrap_err();
    assert!(mismatched
        .to_string()
        .contains("differs from candidate_merge_sha"));

    let missing = commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: MERGE,
        },
        &backend_actor(),
    )
    .unwrap_err();
    assert!(missing.to_string().contains("no passing result"));
    assert_eq!(
        get_task_execution(&conn, &exec).unwrap().unwrap().status,
        TaskExecutionStatus::Applying
    );

    record_validation_run(
        &conn,
        &exec,
        Some(MERGE),
        &ValidationSpec {
            command: "cargo test".into(),
            quick_exec_id: None,
            timeout_secs: Some(600),
        },
        Some(1),
        Some(50),
        Some("failed"),
    )
    .unwrap();
    assert!(commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: MERGE,
        },
        &backend_actor(),
    )
    .is_err());

    record_validation_run(
        &conn,
        &exec,
        Some(MERGE),
        &ValidationSpec {
            command: "cargo test".into(),
            quick_exec_id: None,
            timeout_secs: Some(600),
        },
        Some(0),
        Some(60),
        Some("passed"),
    )
    .unwrap();
    let completed = commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: MERGE,
        },
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        completed,
        IntegrationCheckpointOutcome::Committed {
            status: TaskExecutionStatus::Done
        }
    );
    let execution = get_task_execution(&conn, &exec).unwrap().unwrap();
    assert_eq!(execution.integrated_sha.as_deref(), Some(MERGE));
    assert_eq!(execution.status, TaskExecutionStatus::Done);
}

/// A retried step must not write twice. The status gate is the guard: replaying an
/// already-committed step reports where the execution really stands instead of
/// re-pinning an anchor the saga has already moved past.
#[test]
fn replaying_an_integration_step_does_not_write_again() {
    const TARGET: &str = "3333333333333333333333333333333333333333";
    const OTHER: &str = "4444444444444444444444444444444444444444";

    let conn = setup();
    let exec = launch_and_drive(
        &conn,
        "t-saga-replay",
        901,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
            TaskExecutionStatus::AwaitingReview,
            TaskExecutionStatus::Approved,
        ],
    );

    commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::CandidateAnchored { target_sha: TARGET },
        &backend_actor(),
    )
    .unwrap();

    let replay = commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::CandidateAnchored { target_sha: OTHER },
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        replay,
        IntegrationCheckpointOutcome::NotInStep {
            status: TaskExecutionStatus::Integrating
        }
    );

    let anchor: Option<String> = conn
        .query_row(
            "SELECT candidate_target_sha FROM task_executions WHERE id = ?1",
            params![exec],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        anchor.as_deref(),
        Some(TARGET),
        "the original anchor must survive a replay"
    );
}

/// Drive an execution all the way to `Done`, satisfying the merge-sha invariant
/// the state machine enforces before an execution may finish.
fn launch_and_finish(conn: &Connection, task_id: &str, number: i64) -> String {
    let execution = launch_and_drive(
        conn,
        task_id,
        number,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
            TaskExecutionStatus::AwaitingReview,
            TaskExecutionStatus::Approved,
            TaskExecutionStatus::Integrating,
            TaskExecutionStatus::Validating,
            TaskExecutionStatus::Applying,
        ],
    );
    conn.execute(
        "UPDATE task_executions SET candidate_merge_sha = \
         'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', integrated_sha = \
         'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa' WHERE id = ?1",
        [&execution],
    )
    .unwrap();
    assert!(transition_execution(
        conn,
        &execution,
        TaskExecutionStatus::Done,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap());
    execution
}

#[test]
fn a_finished_delivery_is_not_automatically_an_important_card() {
    let conn = setup();
    let execution = launch_and_finish(&conn, "task-ordinary-delivery", 9919);
    let message_id = format!("orch-principal-terminal:{execution}:Done");
    let messages = crate::db::discussions::list_messages(&conn, DISC).unwrap();
    assert!(
        messages.iter().any(|message| message.id == message_id),
        "ordinary acceptance still leaves its durable principal notification"
    );
    assert_eq!(
        crate::db::discussion_important::list(&conn, DISC, None)
            .unwrap()
            .total_all,
        0,
        "only an explicit publication may select an accepted delivery as important"
    );
    let replay_error = transition_execution(
        &conn,
        &execution,
        TaskExecutionStatus::Done,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap_err();
    assert!(replay_error
        .to_string()
        .contains("illegal task-execution transition Done -> Done"));
    assert_eq!(
        crate::db::discussion_important::list(&conn, DISC, None)
            .unwrap()
            .total_all,
        0
    );
}

// ── KT-373 — durable authorisation for reclaiming build artefacts ────────────
//
// Terminal is necessary and NOT sufficient. Each test below is a way a
// worktree can be finished on paper and still in use in fact.

/// Attach a managed workspace row to an execution, at a canonical path.
fn seed_managed_workspace(
    conn: &Connection,
    id: &str,
    execution_id: &str,
    canonical_path: &str,
    state: &str,
    session_pk: Option<i64>,
) {
    conn.execute(
        "INSERT INTO discussion_workspaces \
         (id, disc_id, session_pk, project_id, workspace_path, canonical_path, branch, \
          ownership, state, created_at, updated_at, task_execution_id) \
         VALUES (?1, ?2, ?3, 'p1', ?4, ?4, 'kt/branch', 'managed', ?5, \
                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', ?6)",
        params![id, DISC, session_pk, canonical_path, state, execution_id],
    )
    .unwrap();
}

#[test]
fn a_windows_worktree_saved_with_mixed_separators_keeps_its_owner_and_lease() {
    let conn = setup();
    let old = r"C:\repo\.kronn/worktrees\task-one";
    let native = r"C:\repo\.kronn\worktrees\task-one";
    let exec = launch_and_finish(&conn, "task-windows", 9101);
    seed_managed_workspace(&conn, "ws", &exec, old, "detached", None);
    seed_session(&conn, 4243, "Codex", "sess-win");
    conn.execute(
        "INSERT INTO discussion_workspace_history_leases
         (id, disc_id, session_pk, canonical_path, branch, backup_ref, head_sha,
          acquired_at, expires_at)
         VALUES ('lease', ?1, 4243, ?2, 'kt/branch', 'refs/kronn/backup', 'deadbeef',
                 '2026-01-01T00:00:00Z', '2099-01-01T00:00:00Z')",
        params![DISC, old],
    )
    .unwrap();
    conn.execute(
        "UPDATE discussions SET workspace_path = ?1 WHERE id = ?2",
        params![old, DISC],
    )
    .unwrap();
    assert!(disk_owner_of_workspace(&conn, native).unwrap().is_none());
    assert_eq!(repair_windows_worktree_paths(&conn).unwrap(), 4);
    assert_eq!(repair_windows_worktree_paths(&conn).unwrap(), 0);
    assert_eq!(
        disk_owner_of_workspace(&conn, native)
            .unwrap()
            .unwrap()
            .execution_id,
        exec
    );
    assert!(matches!(worktree_cleanup_liveness(&conn, native).unwrap(),
        crate::core::worktree::ExecutionLiveness::Active(reason) if reason.contains("lease")));
    assert!(workspace_row_names_path(&conn, native).unwrap());
    assert!(!workspace_row_names_path(&conn, r"C:\repo\.kronn\worktrees\task-two").unwrap());
}

#[test]
fn conflicting_windows_workspace_leases_leave_only_that_checkout_unchanged() {
    let conn = setup();
    let old = r"C:\repo\.kronn/worktrees\task";
    let native = r"C:\repo\.kronn\worktrees\task";
    let exec = launch_and_finish(&conn, "task-conflict", 9103);
    seed_managed_workspace(&conn, "blocked", &exec, old, "detached", None);
    let other = launch_and_finish(&conn, "task-other", 9104);
    seed_managed_workspace(
        &conn,
        "other",
        &other,
        r"C:\repo\.kronn/worktrees\other",
        "detached",
        None,
    );
    seed_session(&conn, 4243, "Codex", "sess-win");
    conn.execute(
        "UPDATE discussions SET workspace_path = ?1 WHERE id = ?2",
        params![old, DISC],
    )
    .unwrap();
    for (id, path) in [("first", old), ("second", native)] {
        conn.execute(
            "INSERT INTO discussion_workspace_history_leases
             (id, disc_id, session_pk, canonical_path, branch, backup_ref, head_sha,
              acquired_at, expires_at)
             VALUES (?1, ?2, 4243, ?3, 'main', 'refs/kronn/backup', 'deadbeef',
                     '2026-01-01T00:00:00Z', '2099-01-01T00:00:00Z')",
            params![id, DISC, path],
        )
        .unwrap();
    }
    assert_eq!(repair_windows_worktree_paths(&conn).unwrap(), 2);
    assert!(
        disk_owner_of_workspace(&conn, r"C:\repo\.kronn\worktrees\other")
            .unwrap()
            .is_some()
    );
    assert_eq!(
        disk_owner_of_workspace(&conn, old)
            .unwrap()
            .unwrap()
            .execution_id,
        exec
    );
    if cfg!(windows) {
        assert!(workspace_row_names_path(&conn, native).unwrap());
    }
    for path in [old, native] {
        let count: i64 = conn.query_row(
            "SELECT count(*) FROM discussion_workspace_history_leases WHERE canonical_path = ?1",
            [path], |row| row.get(0)).unwrap();
        assert_eq!(count, 1);
    }
    let stored: String = conn
        .query_row(
            "SELECT workspace_path FROM discussions WHERE id = ?1",
            [DISC],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored, old);
}

#[test]
fn a_windows_worktree_claimed_by_two_discussions_stays_protected() {
    let conn = setup();
    let old = r"C:\repo\.kronn/worktrees\claimed";
    let native = r"C:\repo\.kronn\worktrees\claimed";
    conn.execute(
        "INSERT INTO discussions (id, title, project_id, created_at, updated_at)
         VALUES ('second', 'D2', 'p1', '2026-01-01', '2026-01-01')",
        [],
    )
    .unwrap();
    for (disc, path) in [(DISC, old), ("second", native)] {
        conn.execute(
            "INSERT INTO discussion_workspaces
             (id, disc_id, project_id, workspace_path, canonical_path, branch, ownership,
              state, created_at, updated_at)
             VALUES (?1, ?1, 'p1', ?2, ?2, 'main', 'managed', 'attached', '2026-01-01', '2026-01-01')",
            params![disc, path],
        ).unwrap();
    }
    assert_eq!(repair_windows_worktree_paths(&conn).unwrap(), 0);
    for (disc, path) in [(DISC, old), ("second", native)] {
        let pair: (String, String) = conn.query_row(
            "SELECT workspace_path, canonical_path FROM discussion_workspaces WHERE disc_id = ?1",
            [disc], |row| Ok((row.get(0)?, row.get(1)?)),
        ).unwrap();
        assert_eq!(pair, (path.to_string(), path.to_string()));
    }
    assert!(workspace_row_names_path(&conn, native).unwrap());
}

#[test]
fn a_windows_workflow_run_is_found_after_repair_without_rewriting_unrelated_paths() {
    let conn = setup();
    conn.execute(
        "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
         VALUES ('wf', 'W', '{}', '[]', '2026-01-01', '2026-01-01')",
        [],
    )
    .unwrap();
    let unrelated = r"C:\repo\.kronn/worktrees-other\run";
    for (id, path) in [
        ("run", r"C:\repo\.kronn/worktrees\run"),
        ("other", unrelated),
    ] {
        conn.execute(
            "INSERT INTO workflow_runs (id, workflow_id, status, workspace_path, started_at)
             VALUES (?1, 'wf', 'Running', ?2, '2026-01-01')",
            params![id, path],
        )
        .unwrap();
    }
    assert_eq!(repair_windows_worktree_paths(&conn).unwrap(), 1);
    for path in [r"C:\repo\.kronn\worktrees\run", unrelated] {
        assert!(
            crate::db::discussion_workspaces::is_registered_managed_checkout(
                &conn,
                std::path::Path::new(path)
            )
        );
    }
}

#[test]
fn a_worktree_name_alone_protects_a_checkout_with_another_parent() {
    let conn = setup();
    let exec = launch_and_finish(&conn, "task-alias", 9102);
    let old = std::path::Path::new("first").join("claimed");
    seed_managed_workspace(&conn, "ws", &exec, old.to_str().unwrap(), "detached", None);
    assert!(workspace_row_names_path(&conn, "other/claimed").unwrap());
    assert!(!workspace_row_names_path(&conn, "other/unclaimed").unwrap());
}

#[test]
fn git_commit_authority_requires_the_exact_working_managed_workspace() {
    let conn = setup();
    let execution = launch_and_drive(
        &conn,
        "task-native-commit",
        9010,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
        ],
    );
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) \
         VALUES ('disc-native-worker', 'Worker', '2026-01-01T00:00:00Z', \
                 '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO discussion_workspaces \
         (id, disc_id, project_id, workspace_path, canonical_path, branch, head_sha, \
          ownership, state, created_at, updated_at, task_execution_id) \
         VALUES ('ws-native-commit', 'disc-native-worker', 'p1', '/repo/task', \
                 '/repo/task', 'task/branch', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', \
                 'managed', 'attached', '2026-01-01T00:00:00Z', \
                 '2026-01-01T00:00:00Z', ?1)",
        [&execution],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions \
            SET sub_discussion_id = 'disc-native-worker', workspace_id = 'ws-native-commit' \
          WHERE id = ?1",
        [&execution],
    )
    .unwrap();

    let authorised =
        managed_working_execution_for_workspace(&conn, "disc-native-worker", "/repo/task")
            .unwrap()
            .expect("the exact active managed execution must be resolved");
    assert_eq!(authorised.id, execution);
    assert!(
        managed_working_execution_for_workspace(&conn, DISC, "/repo/task")
            .unwrap()
            .is_none()
    );
    assert!(
        managed_working_execution_for_workspace(&conn, "disc-native-worker", "/repo/other",)
            .unwrap()
            .is_none()
    );

    conn.execute(
        "UPDATE discussion_workspaces SET ownership = 'external' WHERE id = 'ws-native-commit'",
        [],
    )
    .unwrap();
    assert!(
        managed_working_execution_for_workspace(&conn, "disc-native-worker", "/repo/task",)
            .unwrap()
            .is_none()
    );
    conn.execute(
        "UPDATE discussion_workspaces SET ownership = 'managed' WHERE id = 'ws-native-commit'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_executions SET status = 'AwaitingReview' WHERE id = ?1",
        [&execution],
    )
    .unwrap();
    assert!(
        managed_working_execution_for_workspace(&conn, "disc-native-worker", "/repo/task",)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_finished_execution_with_nothing_holding_it_authorises_cleanup() {
    let conn = setup();
    let execution = launch_and_finish(&conn, "task-cleanup-ok", 9001);
    seed_managed_workspace(
        &conn,
        "ws-ok",
        &execution,
        "/repo/.kronn/worktrees/a",
        "detached",
        None,
    );

    assert_eq!(
        worktree_cleanup_liveness(&conn, "/repo/.kronn/worktrees/a").unwrap(),
        crate::core::worktree::ExecutionLiveness::Terminal,
    );
}

#[test]
fn a_worktree_mid_review_is_refused_without_any_extra_check() {
    // Review, integration and validation are deliberately non-terminal, so the
    // status check alone already covers "someone is looking at this".
    let conn = setup();
    let execution = launch_and_drive(
        &conn,
        "task-cleanup-review",
        9002,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
            TaskExecutionStatus::AwaitingReview,
        ],
    );
    seed_managed_workspace(
        &conn,
        "ws-review",
        &execution,
        "/repo/.kronn/worktrees/b",
        "attached",
        None,
    );

    let verdict = worktree_cleanup_liveness(&conn, "/repo/.kronn/worktrees/b").unwrap();
    match verdict {
        crate::core::worktree::ExecutionLiveness::Active(reason) => {
            assert!(reason.contains("AwaitingReview"), "got: {reason}");
        }
        other => panic!("a worktree under review must be refused, got {other:?}"),
    }
}

#[test]
fn a_finished_execution_whose_session_is_still_attached_is_refused() {
    // The 2026-08-21 shape exactly: the work is over on paper, the agent is
    // still in the directory between builds. A process scan said "idle"; the
    // session row says otherwise.
    let conn = setup();
    seed_session(&conn, 4242, "ClaudeCode", "sess-live");
    let execution = launch_and_finish(&conn, "task-cleanup-attached", 9003);
    seed_managed_workspace(
        &conn,
        "ws-attached",
        &execution,
        "/repo/.kronn/worktrees/c",
        "attached",
        Some(4242),
    );

    match worktree_cleanup_liveness(&conn, "/repo/.kronn/worktrees/c").unwrap() {
        crate::core::worktree::ExecutionLiveness::Active(reason) => {
            assert!(reason.contains("still attached"), "got: {reason}");
        }
        other => panic!("a live attached session must refuse cleanup, got {other:?}"),
    }
}

#[test]
fn an_unreleased_worker_lease_refuses_even_a_detached_finished_worktree() {
    let conn = setup();
    seed_session(&conn, 4243, "Codex", "sess-lease");
    let execution = launch_and_finish(&conn, "task-cleanup-lease", 9004);
    seed_managed_workspace(
        &conn,
        "ws-lease",
        &execution,
        "/repo/.kronn/worktrees/d",
        "detached",
        None,
    );
    conn.execute(
        "INSERT INTO discussion_workspace_history_leases \
         (id, disc_id, session_pk, canonical_path, branch, backup_ref, head_sha, \
          acquired_at, expires_at) \
         VALUES ('lease-1', ?1, 4243, '/repo/.kronn/worktrees/d', 'kt/branch', \
                 'refs/kronn/backup', 'deadbeef', '2026-01-01T00:00:00Z', \
                 '2099-01-01T00:00:00Z')",
        params![DISC],
    )
    .unwrap();

    match worktree_cleanup_liveness(&conn, "/repo/.kronn/worktrees/d").unwrap() {
        crate::core::worktree::ExecutionLiveness::Active(reason) => {
            assert!(reason.contains("lease"), "got: {reason}");
        }
        other => panic!("an unreleased lease must refuse cleanup, got {other:?}"),
    }
}

#[test]
fn an_external_workspace_is_never_ours_to_reclaim() {
    let conn = setup();
    let execution = launch_and_finish(&conn, "task-cleanup-external", 9005);
    conn.execute(
        "INSERT INTO discussion_workspaces \
         (id, disc_id, project_id, workspace_path, canonical_path, branch, ownership, \
          state, created_at, updated_at, task_execution_id) \
         VALUES ('ws-ext', ?1, 'p1', '/user/checkout', '/user/checkout', 'main', 'external', \
                 'attached', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', ?2)",
        params![DISC, execution],
    )
    .unwrap();

    match worktree_cleanup_liveness(&conn, "/user/checkout").unwrap() {
        crate::core::worktree::ExecutionLiveness::Active(reason) => {
            assert!(reason.contains("external"), "got: {reason}");
        }
        other => panic!("an external checkout is never cleaned, got {other:?}"),
    }
}

#[test]
fn a_path_no_workspace_row_claims_refuses_instead_of_defaulting_to_clean() {
    // An unclaimed directory is an inconsistency to report, not a directory to
    // delete. Silence must never read as permission.
    let conn = setup();
    match worktree_cleanup_liveness(&conn, "/repo/.kronn/worktrees/ghost").unwrap() {
        crate::core::worktree::ExecutionLiveness::Unknown(reason) => {
            assert!(reason.contains("no workspace row"), "got: {reason}");
        }
        other => panic!("an unclaimed path must be Unknown, got {other:?}"),
    }
}

#[test]
fn a_reclaim_leaves_a_durable_record_that_outlives_the_logs() {
    // KT-373 DoD-11. `tracing` answers "what happened" while the process lives.
    // A deletion that took gigabytes off the disk has to stay answerable after
    // the logs rotate — on whose authority, on which target, for how much.
    let conn = setup();
    let execution = launch_and_finish(&conn, "task-audit-ok", 9101);
    seed_managed_workspace(
        &conn,
        "ws-audit",
        &execution,
        "/repo/.kronn/worktrees/e",
        "detached",
        None,
    );

    record_artifact_reclaim(&conn, "/repo/.kronn/worktrees/e", Ok((4_000_000_000, true))).unwrap();

    let (action, changes, actor): (String, String, String) = conn
        .query_row(
            "SELECT action, changes_json, actor_kind FROM task_execution_events
              WHERE task_execution_id = ?1 AND action LIKE 'build_artifacts%'",
            params![execution],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(action, "build_artifacts_reclaimed");
    assert_eq!(actor, "backend");
    let changes: serde_json::Value = serde_json::from_str(&changes).unwrap();
    assert_eq!(changes["bytes_reclaimed"], 4_000_000_000u64);
    // A floor must never be readable as a measurement.
    assert_eq!(changes["bytes_are_partial"], true);
    assert_eq!(changes["target"], "/repo/.kronn/worktrees/e");
}

#[test]
fn a_refused_reclaim_is_recorded_too_with_its_reason() {
    // A disk that stayed full because cleanup was declined looks nothing like
    // one nobody tried to clean. Only the record tells them apart.
    let conn = setup();
    let execution = launch_and_finish(&conn, "task-audit-refused", 9102);
    seed_managed_workspace(
        &conn,
        "ws-audit-r",
        &execution,
        "/repo/.kronn/worktrees/f",
        "detached",
        None,
    );

    record_artifact_reclaim(
        &conn,
        "/repo/.kronn/worktrees/f",
        Err("Cargo holds a build lock".into()),
    )
    .unwrap();

    let (action, changes): (String, String) = conn
        .query_row(
            "SELECT action, changes_json FROM task_execution_events
              WHERE task_execution_id = ?1 AND action LIKE 'build_artifacts%'",
            params![execution],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(action, "build_artifacts_refused");
    let changes: serde_json::Value = serde_json::from_str(&changes).unwrap();
    assert!(changes["reason"].as_str().unwrap().contains("build lock"));
}

#[test]
fn an_unowned_path_is_not_forced_into_someone_elses_audit_trail() {
    // No owning execution means no row this event could honestly hang from.
    // Inventing one would corrupt another execution's history to avoid an audit
    // gap we can simply name.
    let conn = setup();
    record_artifact_reclaim(&conn, "/repo/.kronn/worktrees/ghost", Ok((1, false)))
        .expect("an unowned path is not an error");

    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_execution_events WHERE action LIKE 'build_artifacts%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        count, 0,
        "nothing is attributed to an execution that owns nothing"
    );
}

/// KT-619 — `request_changes` is a steering event in the CHILD room, and the
/// card is minted in the same transaction as the findings message.
///
/// DoD-2 asks that the EXISTING steering events produce the required cards.
/// This is the second of them; the terminal and the campaign human gate are
/// covered by `failed_child_stops_campaign_until_a_human_decides`.
#[test]
fn requested_changes_publish_a_steering_card_beside_the_findings() {
    const CHILD: &str = "disc-review-child";
    let conn = setup();
    seed_task(&conn, "t-review-card", 1310);
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) \
         VALUES (?1, 'child', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        params![CHILD],
    )
    .unwrap();
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-review-card", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    conn.execute(
        "UPDATE task_executions SET sub_discussion_id = ?2 WHERE id = ?1",
        params![&execution.id, CHILD],
    )
    .unwrap();
    for status in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
        TaskExecutionStatus::AwaitingReview,
    ] {
        transition_execution(
            &conn,
            &execution.id,
            status,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
    }

    let findings_message = DiscussionMessage {
        id: format!("orch-review-findings:{}:0", execution.id),
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content: "**Changements demandés**\n\n- corriger ceci".to_string(),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
    };
    let worker_target = MessageTarget::discussion_agent(AgentType::ClaudeCode);
    let outcome = commit_review_checkpoint(
        &conn,
        &ReviewCheckpoint {
            exec_id: &execution.id,
            attempt_no: 0,
            verdict: ReviewVerdict::RequestChanges,
            decision_json: r#"{"version":"1","decision":"request_changes"}"#,
            findings: Some(ReviewFindingsDelivery {
                child_discussion_id: CHILD,
                message: &findings_message,
                worker_target: &worker_target,
            }),
            escalation: None,
            token_escalation: None,
            reactivation: None,
            native_dispatch: None,
            carried_dod: &[],
            actor: &backend_actor(),
        },
    )
    .unwrap();
    assert!(matches!(
        outcome,
        ReviewCheckpointOutcome::ChangesRequested | ReviewCheckpointOutcome::Escalated
    ));

    let cards = crate::db::discussion_important::list(&conn, CHILD, None).unwrap();
    assert_eq!(cards.total, 1, "a returned delivery is a steering event");
    let card = &cards.items[0];
    assert_eq!(
        card.category,
        crate::db::discussion_important::ImportantCategory::BlockingAlert
    );
    assert_eq!(card.message_id, findings_message.id);
    assert_eq!(
        card.author_kind,
        crate::db::discussion_important::ImportantAuthorKind::Orchestrator,
        "the server authored it — no worker can mint one, here or anywhere"
    );
    // The worker owes the fix, and the card says so rather than printing a
    // polite "no action required" on the one event that is entirely an action.
    assert!(card.action_required.required);
    assert_eq!(card.action_required.owner.as_deref(), Some("Worker"));
    assert_eq!(
        card.references.execution_id.as_deref(),
        Some(execution.id.as_str())
    );
    assert_eq!(card.references.task_ref.as_deref(), Some("KT-1310"));

    // One event, one message, one card. The card did not mint a SECOND message
    // beside the findings, and no other message in the room acquired one — the
    // card is an object pointing at the event, never a reclassification.
    let messages: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE discussion_id = ?1",
            [CHILD],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        messages, 1,
        "the card rode the findings message, not a new one"
    );

    // Replay: the same checkpoint committed again finds the same dedup key and
    // publishes nothing. A resume after a restart must not double the card.
    let replayed = commit_review_checkpoint(
        &conn,
        &ReviewCheckpoint {
            exec_id: &execution.id,
            attempt_no: 0,
            verdict: ReviewVerdict::RequestChanges,
            decision_json: r#"{"version":"1","decision":"request_changes"}"#,
            findings: Some(ReviewFindingsDelivery {
                child_discussion_id: CHILD,
                message: &findings_message,
                worker_target: &worker_target,
            }),
            escalation: None,
            token_escalation: None,
            reactivation: None,
            native_dispatch: None,
            carried_dod: &[],
            actor: &backend_actor(),
        },
    );
    // The second commit is refused by the execution's own state machine, which
    // is the point: the card cannot double because the event cannot re-happen.
    assert!(matches!(
        replayed,
        Ok(ReviewCheckpointOutcome::NotReviewable { .. })
            | Ok(ReviewCheckpointOutcome::ExecutionRaced)
    ));
    assert_eq!(
        crate::db::discussion_important::list(&conn, CHILD, None)
            .unwrap()
            .total,
        1
    );
}

/// KT-647 — a campaign execution may be parked on a human more than once.
///
/// The first version of the gate card keyed its message on `(run, execution,
/// side)` — the identity of the EXECUTION, not of the OCCURRENCE — and inserted
/// it with no existence guard. A second escalation therefore re-inserted the
/// same `messages.id`, the UNIQUE constraint fired inside `transition_execution`'s
/// savepoint, and the whole transition rolled back: the execution could never
/// escalate again, so no human was ever asked a second time.
#[test]
fn a_campaign_execution_can_be_parked_on_a_human_more_than_once() {
    for language in ["fr", "en", "es", "zh"] {
        park_a_campaign_twice(language);
    }
}

fn park_a_campaign_twice(language: &str) {
    let conn = setup();
    conn.execute(
        "UPDATE discussions SET language = ?2 WHERE id = ?1",
        [DISC, language],
    )
    .unwrap();
    seed_plan_task(&conn, "t-gate-twice", 1311, 0, "active");
    let run = campaign(&conn, 1, 1);
    let selection = run.default_worker.clone().unwrap();
    let mut input = LaunchSingleTaskInput::new("t-gate-twice", DISC);
    input.project_id = Some("p1".into());
    input.worker_target_kind = Some(selection.target.kind);
    input.worker_agent_type = Some(agent_type_to_db(&selection.target.agent_type));
    let execution = launch_task_in_run(&conn, &run.id, &input, &selection, &backend_actor())
        .unwrap()
        .execution;

    // Two real cycles, through the real state machine. `Escalated -> Escalated`
    // is refused by `can_transition_to`, so a second gate genuinely requires
    // leaving and coming back — which is exactly the path that used to break.
    for cycle in 0..2 {
        assert!(
            transition_execution(
                &conn,
                &execution.id,
                TaskExecutionStatus::Escalated,
                &backend_actor(),
                serde_json::json!({ "cycle": cycle }),
            )
            .unwrap(),
            "escalation {cycle} must commit"
        );
        assert_eq!(
            get_orchestration_run(&conn, &run.id)
                .unwrap()
                .unwrap()
                .control_state,
            OrchestrationControlState::AwaitingHuman,
            "escalation {cycle} must park the campaign"
        );
        assert!(
            transition_execution(
                &conn,
                &execution.id,
                TaskExecutionStatus::Working,
                &backend_actor(),
                serde_json::json!({ "human_decision": "resume" }),
            )
            .unwrap(),
            "resume {cycle} must commit"
        );
        assert_eq!(
            get_orchestration_run(&conn, &run.id)
                .unwrap()
                .unwrap()
                .control_state,
            OrchestrationControlState::Running,
            "resume {cycle} must restart the campaign"
        );
    }

    // One card per occurrence, in order: parked, released, parked, released.
    let cards = crate::db::discussion_important::list(&conn, DISC, None).unwrap();
    let kinds: Vec<_> = cards.items.iter().map(|item| item.category).collect();
    assert_eq!(
        kinds,
        vec![
            crate::db::discussion_important::ImportantCategory::HumanActionRequired,
            crate::db::discussion_important::ImportantCategory::Decision,
            crate::db::discussion_important::ImportantCategory::HumanActionRequired,
            crate::db::discussion_important::ImportantCategory::Decision,
        ],
        "each gate and each release is its own steering event"
    );

    // KT-2277 — four leading spaces make Markdown show a paragraph as code.
    for card in &cards.items {
        let content: String = conn
            .query_row(
                "SELECT content FROM messages WHERE id = ?1",
                [&card.message_id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(
            content.lines().all(|line| !line.starts_with("    ")),
            "{content}"
        );
    }

    // Distinct messages, distinct dedup keys. A shared id is the bug itself.
    let messages: std::collections::HashSet<&str> = cards
        .items
        .iter()
        .map(|item| item.message_id.as_str())
        .collect();
    assert_eq!(messages.len(), 4, "each occurrence owns its own message");
    let keys: std::collections::HashSet<&str> = cards
        .items
        .iter()
        .map(|item| item.dedup_key.as_str())
        .collect();
    assert_eq!(keys.len(), 4, "each occurrence owns its own dedup key");

    // The second gate still owes a human something; the second release does not.
    assert!(cards.items[2].action_required.required);
    let human = match language {
        "fr" => "Humain",
        "en" => "Human",
        "es" => "Persona",
        _ => "人工",
    };
    assert_eq!(cards.items[2].action_required.owner.as_deref(), Some(human));
    assert!(!cards.items[3].action_required.required);
}

/// KT-647 — a card may never abort a state transition.
///
/// `publish_steering_card` states the rule three functions above the gate:
/// losing a card is cheaper than aborting a terminal transition. This proves
/// the gate obeys it. A message carrying the id this gate is about to mint is
/// planted first — the shape a restart leaves behind when the message survived
/// and the caller replays — and the escalation must still commit, with no
/// duplicate message and no duplicate card.
#[test]
fn a_replayed_campaign_gate_publishes_nothing_and_breaks_no_transition() {
    let conn = setup();
    seed_plan_task(&conn, "t-gate-replay", 1312, 0, "active");
    let run = campaign(&conn, 1, 1);
    let selection = run.default_worker.clone().unwrap();
    let mut input = LaunchSingleTaskInput::new("t-gate-replay", DISC);
    input.project_id = Some("p1".into());
    input.worker_target_kind = Some(selection.target.kind);
    input.worker_agent_type = Some(agent_type_to_db(&selection.target.agent_type));
    let execution = launch_task_in_run(&conn, &run.id, &input, &selection, &backend_actor())
        .unwrap()
        .execution;

    let planted_id = format!("orch-campaign-gate:{}:{}:awaiting:0", run.id, execution.id);
    let planted = DiscussionMessage {
        id: planted_id.clone(),
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content: "a gate message that survived a restart".to_string(),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
    };
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        &conn,
        DISC,
        &planted,
        &[],
        &[],
        None,
    )
    .unwrap();

    // The transition must commit. Before the guard, this returned Err and the
    // savepoint rolled back — the execution could never escalate again.
    assert!(
        transition_execution(
            &conn,
            &execution.id,
            TaskExecutionStatus::Escalated,
            &backend_actor(),
            serde_json::json!({ "reason": "review budget" }),
        )
        .unwrap(),
        "a duplicate gate message must not abort the escalation"
    );

    // And the durable state moved, which is the point of not aborting.
    assert_eq!(
        get_orchestration_run(&conn, &run.id)
            .unwrap()
            .unwrap()
            .control_state,
        OrchestrationControlState::AwaitingHuman
    );

    let copies: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE id = ?1",
            [&planted_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(copies, 1, "the replay must not double the message");

    // No card: the message this gate would have attached one to was not the one
    // it minted, so it published nothing rather than attaching to a stranger.
    assert_eq!(
        crate::db::discussion_important::list(&conn, DISC, None)
            .unwrap()
            .total,
        0,
        "a skipped gate publishes no card"
    );
}

/// A campaign with one launched execution, for the KT-650 park-card tests.
fn campaign_with_execution(
    conn: &Connection,
    task_id: &str,
    task_number: i64,
) -> (OrchestrationRun, TaskExecution) {
    seed_plan_task(conn, task_id, task_number, 0, "active");
    let run = campaign(conn, 1, 1);
    let selection = run.default_worker.clone().unwrap();
    let mut input = LaunchSingleTaskInput::new(task_id, DISC);
    input.project_id = Some("p1".into());
    input.worker_target_kind = Some(selection.target.kind);
    input.worker_agent_type = Some(agent_type_to_db(&selection.target.agent_type));
    let execution = launch_task_in_run(conn, &run.id, &input, &selection, &backend_actor())
        .unwrap()
        .execution;
    (run, execution)
}

fn fail_execution(conn: &Connection, exec_id: &str) -> bool {
    transition_execution(
        conn,
        exec_id,
        TaskExecutionStatus::Provisioning,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    transition_execution(
        conn,
        exec_id,
        TaskExecutionStatus::Failed,
        &backend_actor(),
        serde_json::json!({ "reason": "worker crashed" }),
    )
    .unwrap()
}

fn gate_cards(conn: &Connection) -> Vec<crate::db::discussion_important::ImportantMessage> {
    crate::db::discussion_important::list(conn, DISC, None)
        .unwrap()
        .items
        .into_iter()
        .filter(|item| {
            item.category == crate::db::discussion_important::ImportantCategory::HumanActionRequired
        })
        .collect()
}

fn run_state(conn: &Connection, run_id: &str) -> OrchestrationControlState {
    get_orchestration_run(conn, run_id)
        .unwrap()
        .unwrap()
        .control_state
}

/// KT-650 — a child that ends `Failed` parks the campaign on a human, so the
/// rail must say who owes what. The terminal card is a fact and owes nothing;
/// the obligation is a second, distinct card.
#[test]
fn a_failed_child_parks_the_campaign_with_a_human_action_card() {
    let conn = setup();
    let (run, execution) = campaign_with_execution(&conn, "t-park-failed", 1650);
    assert!(fail_execution(&conn, &execution.id));
    assert_eq!(
        run_state(&conn, &run.id),
        OrchestrationControlState::AwaitingHuman
    );

    let cards = gate_cards(&conn);
    assert_eq!(cards.len(), 1, "one human-action card for the park");
    let card = &cards[0];
    assert!(card.action_required.required);
    assert_eq!(card.action_required.owner.as_deref(), Some("Humain"));
    assert_eq!(
        card.references.execution_id.as_deref(),
        Some(execution.id.as_str())
    );
    assert!(card.message_id.starts_with("orch-campaign-gate:"));

    // The terminal card is still there, and still owes nothing.
    let all = crate::db::discussion_important::list(&conn, DISC, None).unwrap();
    let terminal: Vec<_> = all
        .items
        .iter()
        .filter(|item| {
            item.category == crate::db::discussion_important::ImportantCategory::BlockingAlert
        })
        .collect();
    assert_eq!(terminal.len(), 1);
    assert!(!terminal[0].action_required.required);
}

/// KT-650 — the three run-level parks of the API layer (child decision, failed
/// automatic launch, blocked plan) each leave their own card, worded for what
/// the human owes.
#[test]
fn every_run_level_park_cause_leaves_a_human_action_card() {
    use crate::db::orchestration::CampaignParkCause::*;
    let mut actions = std::collections::HashSet::new();
    for (index, cause) in [ChildDecision, LaunchFailed, PlanBlocked]
        .into_iter()
        .enumerate()
    {
        let conn = setup();
        seed_plan_task(&conn, "t-park-run", 1651, 0, "active");
        let run = campaign(&conn, 1, 1);
        crate::db::orchestration::park_campaign_awaiting_human(
            &conn,
            &run.id,
            cause,
            "automatic next-task launch failed: `boom`",
            None,
            &backend_actor(),
        )
        .unwrap();
        assert_eq!(
            run_state(&conn, &run.id),
            OrchestrationControlState::AwaitingHuman,
            "cause {index}"
        );
        let cards = gate_cards(&conn);
        assert_eq!(cards.len(), 1, "cause {index} leaves exactly one card");
        assert!(cards[0].action_required.required);
        assert_eq!(cards[0].action_required.owner.as_deref(), Some("Humain"));
        assert!(cards[0].references.execution_id.is_none());
        actions.insert(cards[0].action_required.action.clone().unwrap());
    }
    assert_eq!(actions.len(), 3, "each cause words its own action");
}

/// KT-650 / KT-647 — a campaign parked several times owns one card per
/// occurrence, with no id collision, across both the run-level and the
/// execution-level producer. A repeat park while already parked adds nothing.
#[test]
fn a_campaign_parked_repeatedly_leaves_one_card_per_occurrence() {
    use crate::db::orchestration::CampaignParkCause::*;
    let conn = setup();
    let (run, execution) = campaign_with_execution(&conn, "t-park-twice", 1652);

    let park = |cause| {
        crate::db::orchestration::park_campaign_awaiting_human(
            &conn,
            &run.id,
            cause,
            "blocked",
            None,
            &backend_actor(),
        )
        .unwrap();
    };
    let resume = || {
        set_orchestration_control_state(
            &conn,
            &run.id,
            OrchestrationControlState::Running,
            None,
            &backend_actor(),
        )
        .unwrap();
    };

    park(PlanBlocked);
    park(PlanBlocked); // already parked: same occurrence, no second card
    assert_eq!(gate_cards(&conn).len(), 1);
    resume();
    park(PlanBlocked);
    resume();
    assert!(fail_execution(&conn, &execution.id));

    let cards = gate_cards(&conn);
    assert_eq!(cards.len(), 3, "three occurrences, three cards");
    let messages: std::collections::HashSet<_> =
        cards.iter().map(|c| c.message_id.as_str()).collect();
    let keys: std::collections::HashSet<_> = cards.iter().map(|c| c.dedup_key.as_str()).collect();
    assert_eq!(messages.len(), 3, "each occurrence owns its own message");
    assert_eq!(keys.len(), 3, "each occurrence owns its own dedup key");
}

/// KT-650 — no publication may abort the transition that triggers it. Covered
/// two ways: the id the card would mint is already taken (a replay), and the
/// card store itself is unusable.
#[test]
fn a_park_card_never_aborts_the_transition_that_triggers_it() {
    // Replay: the message id is already taken.
    let conn = setup();
    let (run, execution) = campaign_with_execution(&conn, "t-park-replay", 1653);
    let planted_id = format!("orch-campaign-gate:{}:{}:parked:1", run.id, execution.id);
    let planted = DiscussionMessage {
        id: planted_id.clone(),
        role: MessageRole::User,
        channel: MessageChannel::Main,
        content: "a park message that survived a restart".to_string(),
        agent_type: None,
        timestamp: Utc::now(),
        tokens_used: 0,
        session_tokens_at_message: None,
        recovered_partial: false,
        auth_mode: None,
        model_tier: None,
        model: None,
        cost_usd: None,
        author_pseudo: Some("Orchestrateur".to_string()),
        author_avatar_email: None,
        source_msg_id: None,
        duration_ms: None,
        lint_report: None,
        target_agent: None,
        reply_to_message_id: None,
        author_cli_ordinal: None,
        session_continuity: None,
        access: None,
        kind: Default::default(),
    };
    crate::db::discussions::insert_message_with_targets_and_dispatches_within_tx(
        &conn,
        DISC,
        &planted,
        &[],
        &[],
        None,
    )
    .unwrap();
    assert!(
        fail_execution(&conn, &execution.id),
        "a duplicate park message must not abort the failure"
    );
    assert_eq!(
        run_state(&conn, &run.id),
        OrchestrationControlState::AwaitingHuman
    );
    assert!(
        gate_cards(&conn).is_empty(),
        "a skipped park publishes no card"
    );

    // Broken card store, for the park card only (the terminal card is a
    // separate, older producer): the park and the transition still commit.
    let conn = setup();
    let (run, execution) = campaign_with_execution(&conn, "t-park-broken", 1654);
    conn.execute_batch(
        "CREATE TRIGGER refuse_park_cards BEFORE INSERT ON discussion_important_messages \
         WHEN NEW.dedup_key LIKE '%.parked.%' \
         BEGIN SELECT RAISE(ABORT, 'card store refused'); END",
    )
    .unwrap();
    assert!(
        fail_execution(&conn, &execution.id),
        "an unusable card store must not abort the failure"
    );
    assert_eq!(
        run_state(&conn, &run.id),
        OrchestrationControlState::AwaitingHuman
    );
    set_orchestration_control_state(
        &conn,
        &run.id,
        OrchestrationControlState::Running,
        None,
        &backend_actor(),
    )
    .unwrap();
    crate::db::orchestration::park_campaign_awaiting_human(
        &conn,
        &run.id,
        crate::db::orchestration::CampaignParkCause::PlanBlocked,
        "blocked",
        None,
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        run_state(&conn, &run.id),
        OrchestrationControlState::AwaitingHuman
    );
}

/// KT-793 — a workflow step replayed after a resume takes over the executions its
/// previous session steered, so their notices wake the replayed agent.
#[test]
fn a_replayed_workflow_step_takes_over_the_notices_of_its_earlier_session() {
    let conn = setup();
    conn.execute(
        "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at) \
         VALUES ('wf-793', 'W', '{}', '[]', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO workflow_runs (id, workflow_id, status, started_at) \
         VALUES ('run-793', 'wf-793', 'Running', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    let first = crate::db::workflow_step_rooms::join(
        &conn,
        "run-793",
        "orchestrate",
        DISC,
        "ClaudeCode",
        "s1",
    )
    .unwrap();
    seed_session(&conn, 7930, "Codex", "human-cli");
    let launch = |task: &str, number: i64| {
        seed_task(&conn, task, number);
        launch_single_task(
            &conn,
            &LaunchSingleTaskInput::new(task, DISC),
            &backend_actor(),
        )
        .unwrap()
        .execution
    };
    let steered = launch("t-793-steered", 17931);
    let human = launch("t-793-human", 17932);
    assert!(pin_principal_cli_session(&conn, &steered.id, first.session_pk).unwrap());
    assert!(pin_principal_cli_session(&conn, &human.id, 7930).unwrap());

    let replay = crate::db::workflow_step_rooms::join(
        &conn,
        "run-793",
        "orchestrate",
        DISC,
        "ClaudeCode",
        "s2",
    )
    .unwrap();
    assert_eq!(replay.repinned, 1);
    let room_agent = crate::db::discussions::get_discussion(&conn, DISC)
        .unwrap()
        .unwrap()
        .agent;
    assert_eq!(
        principal_notice_target(&conn, &steered.id, room_agent.clone()).unwrap(),
        MessageTarget::cli(AgentType::ClaudeCode, replay.session_pk),
        "the replayed step is woken by its execution's notices"
    );
    assert_eq!(
        principal_notice_target(&conn, &human.id, room_agent).unwrap(),
        MessageTarget::cli(AgentType::Codex, 7930),
        "a human CLI keeps the executions it steers"
    );
    let first_status: String = conn
        .query_row(
            "SELECT status FROM discussion_sessions WHERE id = ?1",
            [first.session_pk],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        first_status, "left",
        "the interrupted step's session left the room"
    );
}

/// KT-790 — parent-room notices address the CLI steering the execution, and only
/// a live session of that very room can take that role.
#[test]
fn principal_notices_address_the_pinned_parent_room_cli() {
    let conn = setup();
    seed_task(&conn, "t-principal-pin", 1790);
    let execution = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-principal-pin", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution;
    let room_agent = crate::db::discussions::get_discussion(&conn, DISC)
        .unwrap()
        .unwrap()
        .agent;
    assert_eq!(
        principal_notice_target(&conn, &execution.id, room_agent.clone()).unwrap(),
        MessageTarget::discussion_agent(room_agent.clone()),
        "without a pinned principal the room agent keeps the notice"
    );

    seed_session(&conn, 790, "Codex", "cli-principal");
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) \
         VALUES ('disc-elsewhere', 'E', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO discussion_sessions \
         (id, disc_id, agent_type, session_id, role, status, joined_at) \
         VALUES (791, 'disc-elsewhere', 'ClaudeCode', 'cli-elsewhere', 'peer', 'active', \
                 '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    assert!(
        !pin_principal_cli_session(&conn, &execution.id, 791).unwrap(),
        "a session of another room never becomes the principal"
    );
    assert!(pin_principal_cli_session(&conn, &execution.id, 790).unwrap());
    assert!(
        !pin_principal_cli_session(&conn, &execution.id, 790).unwrap(),
        "re-pinning the same session writes nothing"
    );
    assert_eq!(
        principal_notice_target(&conn, &execution.id, room_agent.clone()).unwrap(),
        MessageTarget::cli(AgentType::Codex, 790)
    );

    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Cancelled,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    let notice = format!("orch-principal-terminal:{}:Cancelled", execution.id);
    assert_eq!(
        crate::db::discussions::list_message_targets(&conn, &notice).unwrap(),
        vec![MessageTarget::cli(AgentType::Codex, 790)],
        "the terminal notice wakes the exact principal session"
    );

    conn.execute(
        "UPDATE discussion_sessions SET status = 'left' WHERE id = 790",
        [],
    )
    .unwrap();
    assert_eq!(
        principal_notice_target(&conn, &execution.id, room_agent.clone()).unwrap(),
        MessageTarget::discussion_agent(room_agent),
        "a principal that left the room no longer captures notices"
    );
}

// ─── KT-839 — the principal corrects an execution's validations ─────────────

fn principal_actor() -> OrchestrationActor {
    OrchestrationActor {
        kind: PlanningActorKind::Agent,
        id: Some("Claude Code".into()),
        session_id: Some("adhoc-principal".into()),
        source_message_id: None,
        token_declared: false,
    }
}

fn gate(command: &str) -> ValidationSpec {
    ValidationSpec {
        command: command.into(),
        quick_exec_id: None,
        timeout_secs: None,
    }
}

/// An execution launched with `validations`, driven through `path`.
fn launch_gated(
    conn: &Connection,
    task_id: &str,
    number: i64,
    validations: Vec<ValidationSpec>,
    path: &[TaskExecutionStatus],
) -> (String, String) {
    seed_task(conn, task_id, number);
    let mut input = LaunchSingleTaskInput::new(task_id, DISC);
    input.validations = validations;
    let outcome = launch_single_task(conn, &input, &backend_actor()).unwrap();
    let id = outcome.execution.id;
    for &to in path {
        assert!(
            transition_execution(conn, &id, to, &backend_actor(), serde_json::json!({})).unwrap(),
            "expected transition to {to:?} to be accepted"
        );
    }
    (id, outcome.run.id)
}

fn run_gates(conn: &Connection, run_id: &str) -> Vec<String> {
    get_orchestration_run(conn, run_id)
        .unwrap()
        .unwrap()
        .validations
        .into_iter()
        .map(|spec| spec.command)
        .collect()
}

fn replaced_events(conn: &Connection, exec_id: &str) -> Vec<TaskExecutionEvent> {
    list_execution_events(conn, exec_id)
        .unwrap()
        .into_iter()
        .filter(|event| event.action == "validations_replaced")
        .collect()
}

#[test]
fn replacing_validations_corrects_the_gates_in_place_and_keeps_the_trace() {
    use TaskExecutionStatus::*;
    let conn = setup();
    // KT-830's shape: approved work sent back because its gate could not run.
    let broken = "cd frontend && npx tsc -b --pretty false";
    let (id, run_id) = launch_gated(
        &conn,
        "t-kt830",
        830,
        vec![gate(broken), gate("cargo fmt --check")],
        &[Provisioning, Working, AwaitingReview, ChangesRequested],
    );
    record_validation_run(
        &conn,
        &id,
        Some("candidate-1"),
        &gate(broken),
        None,
        Some(0),
        Some("refused: `cd` is not in the Quick Exec allowlist"),
    )
    .unwrap();
    let before = get_task_execution(&conn, &id).unwrap().unwrap();

    let fixed = vec![
        gate("pnpm --dir frontend exec tsc -b --pretty false"),
        gate("cargo fmt --check"),
    ];
    let replacement =
        replace_execution_validations(&conn, &id, &fixed, &principal_actor(), "cd has no shell")
            .unwrap();

    assert!(replacement.changed);
    assert_eq!(
        replacement
            .previous
            .iter()
            .map(|spec| spec.command.as_str())
            .collect::<Vec<_>>(),
        [broken, "cargo fmt --check"]
    );
    assert_eq!(
        run_gates(&conn, &run_id),
        [
            "pnpm --dir frontend exec tsc -b --pretty false",
            "cargo fmt --check"
        ]
    );

    // No relaunch: the same execution, in the same status, on the same attempt,
    // still attached to the same run and worktree lineage.
    let after = get_task_execution(&conn, &id).unwrap().unwrap();
    assert_eq!(after.id, before.id);
    assert_eq!(after.status, ChangesRequested);
    assert_eq!(after.attempt_no, before.attempt_no);
    assert_eq!(after.orchestration_run_id, run_id);
    assert_eq!(after.review_rounds, before.review_rounds);

    // No loss of trace: the failed run is still on record...
    let runs = list_validation_runs(&conn, &id).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].command, broken);
    assert!(!runs[0].passed());
    // ...and the swap itself is journaled, attributed, with both sides and why.
    let events = replaced_events(&conn, &id);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].actor_kind, PlanningActorKind::Agent);
    assert_eq!(events[0].actor_id.as_deref(), Some("Claude Code"));
    assert_eq!(
        events[0].actor_session_id.as_deref(),
        Some("adhoc-principal")
    );
    assert_eq!(events[0].changes["reason"], "cd has no shell");
    assert_eq!(events[0].changes["previous"][0]["command"], broken);
    assert_eq!(
        events[0].changes["validations"][0]["command"],
        "pnpm --dir frontend exec tsc -b --pretty false"
    );
    assert_eq!(
        (events[0].from_status, events[0].to_status),
        (None, None),
        "a swap is not a status transition"
    );

    // The corrected gate has no result for a candidate yet, so integration will
    // run it; the broken one no longer stands in the way of finishing.
    assert!(!has_passing_validation_run(&conn, &id, "candidate-1", &fixed[0]).unwrap());
}

#[test]
fn replacing_with_the_current_set_writes_and_journals_nothing() {
    use TaskExecutionStatus::*;
    let conn = setup();
    let (id, run_id) = launch_gated(
        &conn,
        "t-noop",
        1,
        vec![gate("cargo test")],
        &[Provisioning, Working],
    );
    let updated_at = get_orchestration_run(&conn, &run_id)
        .unwrap()
        .unwrap()
        .updated_at;

    let replacement = replace_execution_validations(
        &conn,
        &id,
        &[gate("cargo test")],
        &principal_actor(),
        "same",
    )
    .unwrap();

    assert!(!replacement.changed);
    assert!(replaced_events(&conn, &id).is_empty());
    assert_eq!(
        get_orchestration_run(&conn, &run_id)
            .unwrap()
            .unwrap()
            .updated_at,
        updated_at
    );
}

#[test]
fn replacing_with_an_empty_set_removes_every_gate_and_says_so_in_the_journal() {
    use TaskExecutionStatus::*;
    let conn = setup();
    let (id, run_id) = launch_gated(
        &conn,
        "t-empty",
        1,
        vec![gate("cargo test")],
        &[Provisioning, Working],
    );
    let replacement =
        replace_execution_validations(&conn, &id, &[], &principal_actor(), "no gate wanted")
            .unwrap();
    assert!(replacement.changed);
    assert!(run_gates(&conn, &run_id).is_empty());
    let events = replaced_events(&conn, &id);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].changes["validations"], serde_json::json!([]));
    assert_eq!(events[0].changes["previous"][0]["command"], "cargo test");
}

#[test]
fn replacing_validations_is_refused_when_it_would_not_be_the_set_that_runs() {
    use TaskExecutionStatus::*;
    let conn = setup();
    let mut number = 100;
    let mut refused = |label: &str, path: &[TaskExecutionStatus], wanted: &str| {
        number += 1;
        let (id, run_id) = launch_gated(
            &conn,
            &format!("t-refused-{number}"),
            number,
            vec![gate("cargo test")],
            path,
        );
        let error = replace_execution_validations(
            &conn,
            &id,
            &[gate("cargo fmt")],
            &principal_actor(),
            "r",
        )
        .expect_err(label)
        .to_string();
        assert!(error.contains(wanted), "{label}: {error}");
        assert_eq!(
            run_gates(&conn, &run_id),
            ["cargo test"],
            "{label}: a refused swap must change nothing"
        );
        assert!(replaced_events(&conn, &id).is_empty(), "{label}");
    };

    // The running integration read its gates when it started.
    for (label, last) in [
        ("integrating", Integrating),
        ("validating", Validating),
        ("applying", Applying),
    ] {
        let mut path = vec![Provisioning, Working, AwaitingReview, Approved, Integrating];
        match last {
            Validating => path.push(Validating),
            Applying => path.extend([Validating, Applying]),
            _ => {}
        }
        refused(label, &path, "integration is running");
    }
    // A closed history is not rewritten.
    refused(
        "cancelled",
        &[Provisioning, Working, Cancelled],
        "can no longer change",
    );
}

#[test]
fn replacing_validations_is_refused_for_an_execution_of_a_campaign_run() {
    use TaskExecutionStatus::*;
    let conn = setup();
    let (id, run_id) = launch_gated(
        &conn,
        "t-campaign",
        1,
        vec![gate("cargo test")],
        &[Provisioning, Working],
    );
    // The campaign's gates are shared policy, not this execution's to rewrite.
    conn.execute(
        "UPDATE orchestration_runs SET kind = 'campaign' WHERE id = ?1",
        params![run_id],
    )
    .unwrap();

    let error =
        replace_execution_validations(&conn, &id, &[gate("cargo fmt")], &principal_actor(), "r")
            .expect_err("a campaign's shared gates")
            .to_string();
    assert!(error.contains("campaign"), "{error}");
    assert_eq!(run_gates(&conn, &run_id), ["cargo test"]);
}

#[test]
fn replacing_validations_of_an_unknown_execution_is_refused() {
    let conn = setup();
    let error = replace_execution_validations(&conn, "missing", &[], &principal_actor(), "r")
        .expect_err("unknown execution")
        .to_string();
    assert!(error.contains("not found"), "{error}");
}

/// KT-911 — a worker's CLI sessions are listed per attempt and per process, a
/// stale dispatch cannot add one, and pricing a session never erases or
/// duplicates it whichever of the two lands first.
#[test]
fn worker_cli_sessions_are_kept_per_attempt_and_only_the_current_dispatch_writes() {
    let conn = setup();
    let exec_id = launch_and_drive(
        &conn,
        "t-sessions",
        1191,
        &[
            TaskExecutionStatus::Provisioning,
            TaskExecutionStatus::Working,
        ],
    );
    let record = |dispatch: &str, session: &str, cost: Option<&WorkerSessionCost>| {
        record_worker_cli_session(&conn, &exec_id, dispatch, "ClaudeCode", session, cost).unwrap()
    };
    // `task_executions.dispatch_job_id` references a real dispatch job.
    for (n, dispatch) in ["dispatch-a", "dispatch-b"].into_iter().enumerate() {
        conn.execute(
            "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) \
             VALUES (?1, ?2, 'User', 'go', '2026-01-01T00:00:00Z', ?3)",
            params![format!("m-{dispatch}"), DISC, 100 + n as i64],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id, \
                 trigger_sort_order, dedupe_key, chain_prompt_ids_json, status, available_at, \
                 created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?1, '[]', ?5, '2026-01-01T00:00:00Z', \
                 '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            // One running dispatch per room: the earlier launch is over.
            params![
                dispatch,
                DISC,
                format!("m-{dispatch}"),
                100 + n as i64,
                if n == 0 { "Completed" } else { "Running" }
            ],
        )
        .unwrap();
    }
    let unknown = WorkerSessionCost {
        usd: None,
        unknown_reason: Some("cache reads were not reported".into()),
    };
    let known = WorkerSessionCost {
        usd: Some(1.5),
        unknown_reason: None,
    };

    attach_execution_dispatch(&conn, &exec_id, "dispatch-a").unwrap();
    // The price may land before the poll that names the session.
    assert!(record("dispatch-a", "sess-1", Some(&unknown)));
    assert!(
        record("dispatch-a", "sess-1", None),
        "naming it again is a no-op"
    );
    assert!(
        !record("dispatch-old", "sess-stale", None),
        "a dispatch the execution left cannot add a session"
    );
    let sessions = list_worker_cli_sessions(&conn, &exec_id).unwrap();
    assert_eq!(sessions.len(), 1, "{sessions:?}");
    assert_eq!(sessions[0].session_id, "sess-1");
    assert_eq!(sessions[0].attempt_no, 0);
    assert_eq!(sessions[0].cost_usd, None);
    assert_eq!(
        sessions[0].cost_unknown_reason.as_deref(),
        Some("cache reads were not reported"),
        "unknown is a reason, not a zero"
    );

    // The same dispatch relaunched its process: a second session, same attempt.
    assert!(record("dispatch-a", "sess-2", Some(&known)));
    // Pricing the first session again replaces its unknown reason with the figure.
    assert!(record("dispatch-a", "sess-1", Some(&known)));
    assert_eq!(list_worker_cli_sessions(&conn, &exec_id).unwrap().len(), 2);
    // A rework: new dispatch, next attempt. Earlier sessions stay.
    conn.execute(
        "UPDATE task_executions SET attempt_no = 1 WHERE id = ?1",
        [&exec_id],
    )
    .unwrap();
    attach_execution_dispatch(&conn, &exec_id, "dispatch-b").unwrap();
    assert!(record("dispatch-b", "sess-3", None));
    assert!(
        !record("dispatch-a", "sess-late", None),
        "the replaced dispatch is stale now"
    );

    let sessions = list_worker_cli_sessions(&conn, &exec_id).unwrap();
    assert_eq!(
        sessions
            .iter()
            .map(|s| (
                s.attempt_no,
                s.dispatch_job_id.as_str(),
                s.session_id.as_str()
            ))
            .collect::<Vec<_>>(),
        [
            (0, "dispatch-a", "sess-1"),
            (0, "dispatch-a", "sess-2"),
            (1, "dispatch-b", "sess-3"),
        ]
    );
    assert_eq!(sessions[0].cost_usd, Some(1.5));
    assert_eq!(sessions[0].cost_unknown_reason, None);
    assert_eq!(sessions[1].cost_usd, Some(1.5));
    assert_eq!(sessions[2].cost_usd, None);
}

// ── KT-1402 — a DoD edited after launch, and the refusals that follow ──

fn dod_request(sentences: &[&str]) -> Vec<crate::models::CreatePlanningDodItem> {
    sentences
        .iter()
        .map(|sentence| crate::models::CreatePlanningDodItem {
            id: None,
            sentence: (*sentence).into(),
            completed: false,
            verification: None,
        })
        .collect()
}

fn kept_dod_request(conn: &Connection, task_id: &str) -> Vec<crate::models::CreatePlanningDodItem> {
    crate::db::planning::get_task(conn, task_id)
        .unwrap()
        .unwrap()
        .definition_of_done
        .iter()
        .map(|item| crate::models::CreatePlanningDodItem {
            id: Some(item.id.clone()),
            sentence: item.sentence.clone(),
            completed: false,
            verification: None,
        })
        .collect()
}

fn set_task_dod(
    conn: &Connection,
    task_id: &str,
    items: Vec<crate::models::CreatePlanningDodItem>,
) -> Vec<String> {
    let request = crate::models::UpdatePlanningTaskRequest {
        pinned: None,
        title: None,
        description: None,
        status: None,
        priority: None,
        parent_id: None,
        blocked_reason: None,
        rank: None,
        project_ids: None,
        tags: None,
        add_tags: None,
        remove_tags: None,
        add_definition_of_done: None,
        definition_of_done: Some(items),
        links: None,
        actor: crate::models::PlanningActor::default(),
    };
    crate::db::planning::update_task(conn, task_id, &request)
        .unwrap()
        .definition_of_done
        .into_iter()
        .map(|item| item.id)
        .collect()
}

/// A Working execution launched on the DoD the task has now, with a worker room.
fn working_execution_on_current_dod(
    conn: &Connection,
    task_id: &str,
    number: i64,
) -> TaskExecution {
    seed_task(conn, task_id, number);
    let ids = set_task_dod(conn, task_id, dod_request(&["first", "second"]));
    let mut input = LaunchSingleTaskInput::new(task_id, DISC);
    input.worker_dod_ids = Some(ids);
    let execution = launch_single_task(conn, &input, &backend_actor())
        .unwrap()
        .execution;
    let room = format!("room-{task_id}");
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) \
         VALUES (?1, 'Worker', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        params![room],
    )
    .unwrap();
    set_execution_sub_discussion(conn, &execution.id, &room).unwrap();
    for to in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
    ] {
        transition_execution(
            conn,
            &execution.id,
            to,
            &backend_actor(),
            serde_json::json!({}),
        )
        .unwrap();
    }
    get_task_execution(conn, &execution.id).unwrap().unwrap()
}

fn room_messages(conn: &Connection, room: &str) -> Vec<String> {
    conn.prepare("SELECT content FROM messages WHERE discussion_id = ?1")
        .unwrap()
        .query_map([room], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap()
}

#[test]
fn editing_the_dod_of_a_live_execution_re_snapshots_it_and_tells_the_worker() {
    let conn = setup();
    let execution = working_execution_on_current_dod(&conn, "t-dod-edit", 1402);
    assert_eq!(execution.worker_dod_ids.as_ref().map(Vec::len), Some(2));

    // The principal keeps both items and appends a third, after launch.
    let mut items = kept_dod_request(&conn, "t-dod-edit");
    items.extend(dod_request(&["third, added after launch"]));
    let current = set_task_dod(&conn, "t-dod-edit", items);
    assert_eq!(current.len(), 3);

    let after = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(
        after.worker_dod_ids,
        Some(current),
        "the execution adopts the edited DoD instead of refusing every delivery"
    );
    assert_eq!(after.status, TaskExecutionStatus::Working);

    let room = room_messages(&conn, "room-t-dod-edit");
    assert_eq!(room.len(), 1, "the worker is told, once: {room:?}");
    assert!(room[0].contains("exactly 3") || room[0].contains("exactement 3"));
    assert!(room[0].contains("third, added after launch"));

    let events = list_execution_events(&conn, &execution.id).unwrap();
    let adoption = events
        .iter()
        .find(|event| event.action == "dod_readopted")
        .expect("the adoption is journaled");
    assert_eq!(adoption.changes["cause"], "task_dod_edited");

    // An edit that leaves the item set unchanged is not announced again.
    let same = kept_dod_request(&conn, "t-dod-edit");
    set_task_dod(&conn, "t-dod-edit", same);
    assert_eq!(room_messages(&conn, "room-t-dod-edit").len(), 1);
}

#[test]
fn rewording_a_dod_sentence_under_the_same_id_is_announced_to_the_worker() {
    let conn = setup();
    let execution = working_execution_on_current_dod(&conn, "t-dod-reword", 1407);
    let launched = execution.worker_dod_ids.clone().unwrap();

    let mut items = kept_dod_request(&conn, "t-dod-reword");
    items[1].sentence = "second, now with a stricter bar".into();
    let current = set_task_dod(&conn, "t-dod-reword", items);
    assert_eq!(current, launched, "the ids are untouched by a reword");

    let room = room_messages(&conn, "room-t-dod-reword");
    assert_eq!(room.len(), 1, "the worker is told of the reword: {room:?}");
    assert!(room[0].contains("second, now with a stricter bar"));
    let events = list_execution_events(&conn, &execution.id).unwrap();
    assert!(events.iter().any(|event| event.action == "dod_readopted"));

    // Re-saving the same text is a true no-op: nothing more is announced.
    let same = kept_dod_request(&conn, "t-dod-reword");
    set_task_dod(&conn, "t-dod-reword", same);
    assert_eq!(room_messages(&conn, "room-t-dod-reword").len(), 1);
}

#[test]
fn an_accepted_delivery_supersedes_the_refusal_of_the_same_turn_but_keeps_its_event() {
    let conn = setup();
    let execution = working_execution(&conn, "t-refused-then-ok", 1408);
    record_delivery_refusal(
        &conn,
        &execution.id,
        1,
        "first manifest invalid",
        &backend_actor(),
    )
    .unwrap();
    assert!(latest_delivery_refusal(&conn, &execution.id)
        .unwrap()
        .is_some());

    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::AwaitingReview,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();

    assert_eq!(
        latest_delivery_refusal(&conn, &execution.id).unwrap(),
        None,
        "no active refusal once the corrected manifest was accepted"
    );
    let events = list_execution_events(&conn, &execution.id).unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.action == "delivery_refused"),
        "the refusal stays in the journal as history"
    );
}

#[test]
fn a_dod_edit_leaves_an_execution_already_awaiting_review_on_its_snapshot() {
    let conn = setup();
    let execution = working_execution_on_current_dod(&conn, "t-dod-review", 1403);
    let snapshot = execution.worker_dod_ids.clone().unwrap();
    conn.execute(
        "UPDATE task_executions SET status = 'AwaitingReview' WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();

    set_task_dod(&conn, "t-dod-review", dod_request(&["brand new"]));

    let after = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(
        after.worker_dod_ids,
        Some(snapshot),
        "a delivery under review is judged on the launch-time DoD (KT-1291)"
    );
}

/// KT-2125 — the report's (adopted, note) for one live execution of a task.
fn dod_note_for(conn: &Connection, task_id: &str, exec_id: &str) -> (bool, String) {
    let report = crate::db::orchestration::dod_adoption_report(conn, task_id).unwrap();
    let entry = report
        .iter()
        .find(|entry| entry["execution_id"] == exec_id)
        .expect("the live execution is reported");
    (
        entry["adopted"].as_bool().unwrap(),
        entry["note"].as_str().unwrap().to_string(),
    )
}

#[test]
fn dod_adoption_note_says_adopted_when_the_snapshot_is_the_current_dod() {
    let conn = setup();
    let execution = working_execution_on_current_dod(&conn, "t-note-adopted", 1410);

    let (adopted, note) = dod_note_for(&conn, "t-note-adopted", &execution.id);
    assert!(adopted, "{note}");
    assert!(note.starts_with("adopted:"), "{note}");
}

#[test]
fn dod_adoption_note_without_a_snapshot_says_to_cancel_and_relaunch() {
    let conn = setup();
    let execution = working_execution_on_current_dod(&conn, "t-note-nosnap", 1411);
    conn.execute(
        "UPDATE task_executions SET worker_dod_ids_json = NULL WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();
    set_task_dod(&conn, "t-note-nosnap", dod_request(&["edited"]));

    let (adopted, note) = dod_note_for(&conn, "t-note-nosnap", &execution.id);
    assert!(!adopted);
    assert!(
        note.contains("cancel it and launch a fresh execution"),
        "{note}"
    );
}

#[test]
fn dod_adoption_note_under_review_names_request_changes_and_the_approve_rule() {
    let conn = setup();
    let execution = working_execution_on_current_dod(&conn, "t-note-review", 1412);
    conn.execute(
        "UPDATE task_executions SET status = 'AwaitingReview' WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();
    set_task_dod(&conn, "t-note-review", dod_request(&["brand new"]));

    let (adopted, note) = dod_note_for(&conn, "t-note-review", &execution.id);
    assert!(!adopted);
    assert!(note.contains("request_changes"), "{note}");
    assert!(note.contains("dod_verifications"), "{note}");
    assert!(!note.contains("refused"), "{note}");
}

/// The DB only lets a hold record `Provisioning` or `Applying` as its origin, so the
/// note reads the hold through to that origin rather than saying "no origin".
#[test]
fn dod_adoption_note_for_a_hold_reads_through_to_its_origin_status() {
    let conn = setup();
    let execution = working_execution_on_current_dod(&conn, "t-note-held", 1413);
    conn.execute(
        "UPDATE task_executions SET status = 'Blocked', blocked_from_status = 'Applying' \
         WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();
    set_task_dod(&conn, "t-note-held", dod_request(&["brand new"]));

    let (adopted, note) = dod_note_for(&conn, "t-note-held", &execution.id);
    assert!(!adopted);
    assert!(note.contains("can no longer adopt"), "{note}");
    assert!(!note.contains("no recorded origin"), "{note}");
}

#[test]
fn dod_adoption_note_for_an_interrupted_worker_names_reassign_not_resume() {
    let conn = setup();
    let execution = working_execution_on_current_dod(&conn, "t-note-interrupted", 1414);
    conn.execute(
        "UPDATE task_executions SET status = 'Interrupted', interrupted_from_status = 'Working' \
         WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();
    set_task_dod(&conn, "t-note-interrupted", dod_request(&["brand new"]));

    let (adopted, note) = dod_note_for(&conn, "t-note-interrupted", &execution.id);
    assert!(!adopted);
    assert!(note.contains("task_exec_reassign adopts"), "{note}");
    assert!(note.contains("task_exec_resume keeps"), "{note}");
}

#[test]
fn dod_adoption_note_past_delivery_says_it_can_no_longer_adopt() {
    let conn = setup();
    let execution = working_execution_on_current_dod(&conn, "t-note-integrating", 1415);
    conn.execute(
        "UPDATE task_executions SET status = 'Integrating' WHERE id = ?1",
        [&execution.id],
    )
    .unwrap();
    set_task_dod(&conn, "t-note-integrating", dod_request(&["brand new"]));

    let (adopted, note) = dod_note_for(&conn, "t-note-integrating", &execution.id);
    assert!(!adopted);
    assert!(note.contains("Integrating"), "{note}");
    assert!(note.contains("can no longer adopt"), "{note}");
    assert!(note.contains("fresh execution"), "{note}");
}

#[test]
fn reassigning_an_execution_whose_dod_drifted_re_adopts_the_current_dod() {
    let conn = setup();
    let execution = working_execution_on_current_dod(&conn, "t-dod-reassign", 1404);
    // An execution that predates the fix: the task moved on, its snapshot did not.
    set_task_dod(&conn, "t-dod-reassign", dod_request(&["only one now"]));
    conn.execute(
        "UPDATE task_executions SET worker_dod_ids_json = ?2 WHERE id = ?1",
        params![execution.id, r#"["stale-a","stale-b"]"#],
    )
    .unwrap();

    let selection = CampaignWorkerSelection {
        target: MessageTarget::agent(AgentType::ClaudeCode).with_tier(ModelTier::Reasoning),
        model: Some("claude-reasoning".into()),
        profile_id: None,
    };
    let reassigned = reassign_execution_worker(
        &conn,
        &execution.id,
        &selection,
        "worker stuck",
        &backend_actor(),
    )
    .unwrap();

    let current = crate::db::planning::get_task(&conn, "t-dod-reassign")
        .unwrap()
        .unwrap()
        .definition_of_done
        .into_iter()
        .map(|item| item.id)
        .collect::<Vec<_>>();
    assert_eq!(reassigned.worker_dod_ids, Some(current));
}

#[test]
fn a_refused_delivery_is_remembered_until_the_worker_works_again() {
    let conn = setup();
    let execution = working_execution(&conn, "t-refused", 1405);
    assert_eq!(latest_delivery_refusal(&conn, &execution.id).unwrap(), None);

    record_delivery_refusal(&conn, &execution.id, 1, "first refusal", &backend_actor()).unwrap();
    record_delivery_refusal(&conn, &execution.id, 1, "second refusal", &backend_actor()).unwrap();
    assert_eq!(
        latest_delivery_refusal(&conn, &execution.id)
            .unwrap()
            .as_deref(),
        Some("second refusal"),
        "the latest refusal is the one reported"
    );

    // Interrupt, then resume into Working: a fresh turn retires the refusal.
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Interrupted,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    assert!(latest_delivery_refusal(&conn, &execution.id)
        .unwrap()
        .is_some());
    transition_execution(
        &conn,
        &execution.id,
        TaskExecutionStatus::Working,
        &backend_actor(),
        serde_json::json!({}),
    )
    .unwrap();
    assert_eq!(latest_delivery_refusal(&conn, &execution.id).unwrap(), None);
}

fn task_row(conn: &Connection, task_id: &str) -> (String, Option<String>, Option<String>) {
    conn.query_row(
        "SELECT status, awaiting_merge_branch, awaiting_merge_sha \
         FROM planning_tasks WHERE id = ?1",
        [task_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .unwrap()
}

fn close_on_merge(conn: &Connection, task_id: &str) -> bool {
    let tx = conn.unchecked_transaction().unwrap();
    let closed =
        crate::db::planning::close_awaiting_merge_within_tx(&tx, task_id, &backend_actor())
            .unwrap();
    tx.commit().unwrap();
    closed
}

/// KT-1519: an integration into a campaign or feature branch completes the
/// execution but leaves the task open, integrated and awaiting the merge; the
/// merge into the default branch closes it.
#[test]
fn an_integration_into_a_feature_branch_leaves_the_task_open_until_the_merge() {
    let conn = setup();
    let (exec, _) = applying_with_dod(&conn, "t-feature", 910, &[]);
    let landed = commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::IntegratedAwaitingMerge {
            integrated_sha: INTEGRATED,
            branch: "autocode/kt-1495",
        },
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        landed,
        IntegrationCheckpointOutcome::Committed {
            status: TaskExecutionStatus::Done
        }
    );
    assert_eq!(
        get_task_execution(&conn, &exec).unwrap().unwrap().status,
        TaskExecutionStatus::Done
    );
    assert_eq!(
        task_row(&conn, "t-feature"),
        (
            "in_progress".to_string(),
            Some("autocode/kt-1495".to_string()),
            Some(INTEGRATED.to_string())
        ),
        "integrated into a feature branch is not done"
    );
    let summary = crate::db::planning::get_task(&conn, "t-feature")
        .unwrap()
        .unwrap()
        .summary;
    let awaiting = summary.awaiting_merge.expect("the plan shows the wait");
    assert_eq!(awaiting.branch, "autocode/kt-1495");
    assert_eq!(awaiting.sha, INTEGRATED);
    conn.execute(
        "INSERT INTO planning_task_projects (task_id, project_id) VALUES ('t-feature', 'p1')",
        [],
    )
    .unwrap();
    let listed = crate::db::planning::list_awaiting_merge(&conn, "p1").unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].task_id, "t-feature");
    assert_eq!(listed[0].sha, INTEGRATED);
    assert!(
        crate::db::planning::list_awaiting_merge(&conn, "other")
            .unwrap()
            .is_empty(),
        "another project's sweep never sees this task"
    );

    // The merge reached the default branch.
    assert!(close_on_merge(&conn, "t-feature"));
    assert_eq!(
        task_row(&conn, "t-feature"),
        ("done".to_string(), None, None)
    );
    assert!(crate::db::planning::list_awaiting_merge(&conn, "p1")
        .unwrap()
        .is_empty());
    assert!(
        !close_on_merge(&conn, "t-feature"),
        "closing is idempotent: a done task is left alone"
    );
}

/// KT-1519: a campaign is complete once every active task is done or integrated
/// and awaiting its merge; an in-progress task that is not integrated is not.
#[test]
fn a_campaign_completes_with_a_task_awaiting_its_merge_but_not_with_an_unfinished_one() {
    let conn = setup();
    seed_plan_task(&conn, "t-integrated", 1031, 0, "active");
    seed_plan_task(&conn, "t-working", 1032, 1, "active");
    let run = campaign(&conn, 1, 1);
    let complete = |conn: &Connection| {
        set_orchestration_control_state(
            conn,
            &run.id,
            OrchestrationControlState::Completed,
            Some("done"),
            &backend_actor(),
        )
    };
    conn.execute(
        "UPDATE planning_tasks SET status = 'in_progress' \
         WHERE id IN ('t-integrated', 't-working')",
        [],
    )
    .unwrap();
    // The delivery proved its Definition of Done before it was integrated.
    conn.execute(
        "UPDATE planning_task_dod_items SET completed = 1 WHERE task_id = 't-integrated'",
        [],
    )
    .unwrap();
    let tx = conn.unchecked_transaction().unwrap();
    assert!(crate::db::planning::mark_task_awaiting_merge_within_tx(
        &tx,
        "t-integrated",
        "autocode/kt-1495",
        INTEGRATED,
        &backend_actor(),
    )
    .unwrap());
    tx.commit().unwrap();
    assert!(
        complete(&conn).is_err(),
        "a task still being worked on is unfinished"
    );
    conn.execute(
        "UPDATE planning_tasks SET status = 'done' WHERE id = 't-working'",
        [],
    )
    .unwrap();
    assert_eq!(
        complete(&conn).unwrap().control_state,
        OrchestrationControlState::Completed
    );
}

/// KT-1519: an integration into the default branch closes the task at once.
#[test]
fn an_integration_into_the_default_branch_closes_the_task() {
    let conn = setup();
    let (exec, _) = applying_with_dod(&conn, "t-default", 911, &[]);
    commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::Integrated {
            integrated_sha: INTEGRATED,
        },
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        task_row(&conn, "t-default"),
        ("done".to_string(), None, None)
    );
}

/// KT-1519: a live check ticked while the change still waits for its merge does
/// not close the task; the merge then closes it.
#[test]
fn a_live_check_does_not_close_a_task_that_awaits_its_merge() {
    let conn = setup();
    let (exec, _) = applying_with_dod(
        &conn,
        "t-feature-live",
        912,
        &[("dod-live", "Smoke test on main", false)],
    );
    conn.execute(
        "UPDATE planning_task_dod_items SET verification = 'post_integration' \
         WHERE id = 'dod-live'",
        [],
    )
    .unwrap();
    commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::IntegratedAwaitingMerge {
            integrated_sha: INTEGRATED,
            branch: "autocode/kt-1496",
        },
        &backend_actor(),
    )
    .unwrap();
    crate::db::planning::update_dod_item(
        &conn,
        "t-feature-live",
        "dod-live",
        &crate::models::UpdatePlanningDodItemRequest {
            completed: true,
            evidence: Some("checked".to_string()),
            actor: crate::models::PlanningActor::default(),
        },
    )
    .unwrap();
    assert_eq!(
        task_row(&conn, "t-feature-live").0,
        "in_progress",
        "the live check alone does not close an unmerged task"
    );
    assert!(close_on_merge(&conn, "t-feature-live"));
    assert_eq!(task_row(&conn, "t-feature-live").0, "done");
}

/// KT-1519: a human closing an awaiting-merge task by hand drops the marker.
#[test]
fn a_human_close_of_an_awaiting_merge_task_drops_the_marker() {
    let conn = setup();
    let (exec, _) = applying_with_dod(&conn, "t-human", 913, &[]);
    commit_integration_checkpoint(
        &conn,
        &exec,
        IntegrationStep::IntegratedAwaitingMerge {
            integrated_sha: INTEGRATED,
            branch: "autocode/kt-1495",
        },
        &backend_actor(),
    )
    .unwrap();
    let request: crate::models::UpdatePlanningTaskRequest =
        serde_json::from_value(serde_json::json!({ "status": "done" })).unwrap();
    crate::db::planning::update_task(&conn, "t-human", &request).unwrap();
    assert_eq!(task_row(&conn, "t-human"), ("done".to_string(), None, None));
}

/// One decision card of `room`, stored the way the card module stores it: the
/// fence's JSON in `payload_json`, on a message of its own.
fn seed_decision_card(
    conn: &Connection,
    room: &str,
    order: i64,
    key: &str,
    state: &str,
    task_ref: serde_json::Value,
) {
    let message_id = format!("card-message-{key}");
    let stamp = format!("2026-01-01T00:00:{order:02}Z");
    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order) \
         VALUES (?1, ?2, 'Agent', 'card', ?3, ?4)",
        params![message_id, room, stamp, 100 + order],
    )
    .unwrap();
    let payload = serde_json::json!({
        "version": 1,
        "key": key,
        "question": "Which way?",
        "options": [],
        "task_ref": task_ref,
    });
    conn.execute(
        "INSERT INTO discussion_questions \
         (id, discussion_id, source_message_id, fence_index, question_key, payload_json, \
          state, created_at, updated_at) \
         VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7, ?7)",
        params![
            format!("question:{message_id}:0"),
            room,
            message_id,
            key,
            payload.to_string(),
            state,
            stamp
        ],
    )
    .unwrap();
}

/// KT-2022 — the cards that hold a resumed review are the pending ones of the
/// room whose `task_ref` is the task, oldest first.
#[test]
fn pending_decision_cards_for_task_reads_the_task_ref_of_the_payload() {
    let conn = setup();
    conn.execute(
        "INSERT INTO discussions (id, title, created_at, updated_at) \
         VALUES ('disc-other-room', 'O', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
    let task = || serde_json::json!("KT-2022");
    seed_decision_card(&conn, DISC, 9, "gate-second", "pending", task());
    seed_decision_card(&conn, DISC, 1, "gate-first", "pending", task());
    seed_decision_card(&conn, DISC, 2, "gate-answered", "answered", task());
    seed_decision_card(&conn, DISC, 3, "gate-declined", "declined", task());
    seed_decision_card(
        &conn,
        DISC,
        4,
        "other-task",
        "pending",
        serde_json::json!("KT-20220"),
    );
    seed_decision_card(
        &conn,
        DISC,
        5,
        "no-task",
        "pending",
        serde_json::Value::Null,
    );
    seed_decision_card(&conn, "disc-other-room", 6, "other-room", "pending", task());

    assert_eq!(
        pending_decision_cards_for_task(&conn, DISC, "KT-2022").unwrap(),
        ["gate-first", "gate-second"]
    );
    assert!(pending_decision_cards_for_task(&conn, DISC, "KT-1")
        .unwrap()
        .is_empty());
    assert_eq!(
        pending_decision_cards_for_task(&conn, "disc-other-room", "KT-2022").unwrap(),
        ["other-room"]
    );
}

/// KT-2129 — a validation Kronn runs (`Integrating`/`Validating`/`Applying`) can
/// outlast the silent-worker clock: that clock only ever expires a `Working` row.
#[test]
fn a_kronn_run_validation_never_trips_the_silent_worker_clock() {
    let conn = setup();
    let past = (Utc::now() - chrono::Duration::hours(3)).to_rfc3339();
    for (idx, status) in ["Integrating", "Validating", "Applying"]
        .into_iter()
        .enumerate()
    {
        let task = format!("t-validating-{idx}");
        seed_task(&conn, &task, 2300 + idx as i64);
        let execution = launch_single_task(
            &conn,
            &LaunchSingleTaskInput::new(&task, DISC),
            &backend_actor(),
        )
        .unwrap()
        .execution;
        conn.execute(
            "UPDATE task_executions SET status = ?2 WHERE id = ?1",
            params![execution.id, status],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_execution_recovery (task_execution_id, recovery_action, \
                 recovery_reason, last_activity_at, total_deadline_at, activity_deadline_at, \
                 review_deadline_at, human_wait_started_at, assignment_generation, pending, updated_at) \
             VALUES (?1, 'resume_worker', 'clock fixture', ?2, NULL, ?2, NULL, NULL, 0, 0, ?2)",
            params![execution.id, past],
        )
        .unwrap();
    }
    let expired = expired_execution_timeouts(&conn, Utc::now()).unwrap();
    assert!(
        expired.is_empty(),
        "a validation outlasting the activity clock was reported silent: {expired:?}"
    );
}

/// KT-1998 — the values a model check must judge as given: a dash-led id,
/// line breaks or a tab around an id, and a long run of spaces before one.
fn model_id_guard_bad_models() -> Vec<String> {
    vec![
        "--help".into(),
        "\ngpt-5\n".into(),
        "\tgpt-5".into(),
        format!("{}gpt-5", " ".repeat(100_000)),
    ]
}

fn model_id_guard_count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .unwrap()
}

/// KT-1998 — a task worker model (prepare, launch in a campaign, reassign)
/// and a campaign's default worker and reviewer models are refused by the
/// shared rule; nothing is written.
#[test]
fn model_id_guard_task_worker_and_campaign_models_are_refused() {
    let conn = setup();
    seed_plan_task(&conn, "t-guard", 1998, 0, "active");
    for bad in model_id_guard_bad_models() {
        let mut input = LaunchSingleTaskInput::new("t-guard", DISC);
        input.worker_agent_type = Some("Codex".into());
        input.worker_model = Some(bad.clone());
        let error = launch_single_task(&conn, &input, &backend_actor())
            .expect_err("a single-task launch refuses the worker model")
            .to_string();
        assert!(error.contains("worker model"), "{bad:?}: {error}");
    }
    assert_eq!(model_id_guard_count(&conn, "task_executions"), 0);
    assert_eq!(model_id_guard_count(&conn, "orchestration_runs"), 0);

    for bad in model_id_guard_bad_models() {
        let mut input = OrchestrationRunInput::single_task(DISC);
        input.kind = OrchestrationRunKind::Campaign;
        input.default_worker = Some(CampaignWorkerSelection {
            target: MessageTarget::agent(AgentType::Codex),
            model: Some(bad.clone()),
            profile_id: None,
        });
        let error = create_orchestration_run(&conn, &input)
            .expect_err("a campaign refuses its default worker model")
            .to_string();
        assert!(error.contains("default worker model"), "{bad:?}: {error}");
        input.default_worker = None;
        input.reviewer = Some(crate::models::CampaignReviewer {
            kind: crate::models::CampaignReviewerKind::Agent,
            agent: Some(AgentType::ClaudeCode),
            model: Some(bad.clone()),
            connection_id: None,
            defaulted: false,
        });
        let error = create_orchestration_run(&conn, &input)
            .expect_err("a campaign refuses its reviewer model")
            .to_string();
        assert!(error.contains("reviewer model"), "{bad:?}: {error}");
    }
    assert_eq!(model_id_guard_count(&conn, "orchestration_runs"), 0);

    let run = campaign(&conn, 1, 1);
    for bad in model_id_guard_bad_models() {
        let selection = CampaignWorkerSelection {
            target: MessageTarget::agent(AgentType::Codex),
            model: Some(bad.clone()),
            profile_id: None,
        };
        let mut input = LaunchSingleTaskInput::new("t-guard", DISC);
        input.worker_agent_type = Some("Codex".into());
        input.worker_model = selection.model.clone();
        let error = launch_task_in_run(&conn, &run.id, &input, &selection, &backend_actor())
            .expect_err("a campaign launch refuses the worker model")
            .to_string();
        assert!(error.contains("worker model"), "{bad:?}: {error}");
    }
    assert_eq!(model_id_guard_count(&conn, "task_executions"), 0);

    let mut input = LaunchSingleTaskInput::new("t-guard", DISC);
    input.worker_agent_type = Some("Codex".into());
    input.worker_model = Some("gpt-5".into());
    let execution = launch_single_task(&conn, &input, &backend_actor())
        .expect("a plain id is accepted")
        .execution;
    for bad in model_id_guard_bad_models() {
        let selection = CampaignWorkerSelection {
            target: MessageTarget::agent(AgentType::ClaudeCode),
            model: Some(bad.clone()),
            profile_id: None,
        };
        let error =
            reassign_execution_worker(&conn, &execution.id, &selection, "guard", &backend_actor())
                .expect_err("a reassignment refuses the worker model")
                .to_string();
        assert!(error.contains("worker model"), "{bad:?}: {error}");
    }
    let kept = get_task_execution(&conn, &execution.id).unwrap().unwrap();
    assert_eq!(
        kept.worker_model.as_deref(),
        Some("gpt-5"),
        "nothing written"
    );
}

/// KT-2229 — a running command holds the clock for a while, up to the bound of a
/// tool in flight; past it, the notice says which sign was missing.
#[test]
fn a_running_command_holds_the_silent_worker_clock_up_to_its_bound() {
    use crate::db::execution_activity::hold_activity_for_running_command as hold;
    let conn = setup();
    let execution = working_execution(&conn, "t-command", 2229);
    let now = Utc::now();
    conn.execute(
        "UPDATE task_execution_recovery SET last_activity_at = ?2, activity_deadline_at = ?3 \
         WHERE task_execution_id = ?1",
        params![
            execution.id,
            (now - chrono::Duration::minutes(30)).to_rfc3339(),
            (now - chrono::Duration::minutes(10)).to_rfc3339()
        ],
    )
    .unwrap();
    let silent = || {
        expired_execution_timeouts(&conn, Utc::now())
            .unwrap()
            .contains(&(execution.id.clone(), ExecutionTimeoutKind::Activity))
    };
    assert!(silent());
    assert!(!hold(&conn, &execution.id, 20 * 60, 0, now).unwrap());
    assert!(silent(), "past its bound the command counts as hung");
    // Time slept is not part of the bound.
    assert!(hold(&conn, &execution.id, 20 * 60, 15 * 60, now).unwrap());
    assert!(!silent());

    conn.execute(
        "UPDATE task_execution_recovery SET activity_deadline_at = ?2 WHERE task_execution_id = ?1",
        params![execution.id, now.to_rfc3339()],
    )
    .unwrap();
    assert!(apply_execution_timeout_with(
        &conn,
        &execution.id,
        ExecutionTimeoutKind::Activity,
        SilenceEvidence::NoCommand,
    )
    .unwrap());
    let told: String = conn
        .query_row(
            "SELECT content FROM messages WHERE content LIKE '%' || ?1 || '%' \
             ORDER BY rowid DESC LIMIT 1",
            [&execution.id],
            |row| row.get(0),
        )
        .unwrap();
    assert!(
        told.contains("Aucune commande lancée par ce worker")
            || told.contains("No command started by this worker"),
        "{told}"
    );
}

#[test]
fn reassigning_a_verify_only_turn_retires_its_delivery_pin() {
    let conn = setup();
    seed_task(&conn, "t-reassign-verify", 1771);
    let id = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t-reassign-verify", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution
    .id;
    for status in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
    ] {
        transition_execution(&conn, &id, status, &backend_actor(), serde_json::json!({})).unwrap();
    }
    crate::db::worker_reviews::upsert_review(
        &conn,
        &id,
        0,
        "request_changes",
        &serde_json::json!({
            "version": "1", "task_ref": "KT-1771", "decision": "request_changes", "comment": "fix",
            "verify_only": {"head_sha": "a".repeat(40), "checks": [{"command": "cargo test"}]}
        })
        .to_string(),
    )
    .unwrap();
    conn.execute("UPDATE task_executions SET attempt_no=1 WHERE id=?1", [&id])
        .unwrap();
    let reassigned = reassign_execution_worker(
        &conn,
        &id,
        &CampaignWorkerSelection {
            target: MessageTarget::discussion_agent(AgentType::Ollama),
            model: None,
            profile_id: None,
        },
        "new worker needs to edit the worktree",
        &backend_actor(),
    )
    .unwrap();
    assert_eq!(
        reassigned.attempt_no, 2,
        "a replacement has its own full attempt"
    );
    assert!(crate::db::worker_reviews::checked_head(&conn, &reassigned)
        .unwrap()
        .is_none());
    assert_eq!(reassigned.review_rounds, 0, "no additional review round");
    assert!(crate::db::worker_reviews::get_review(&conn, &id, 0)
        .unwrap()
        .is_some());
}
