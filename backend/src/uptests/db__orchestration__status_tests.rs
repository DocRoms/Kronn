//! Journal entries as exposed by the orchestration API.
use crate::db::orchestration::{
    attach_execution_dispatch, get_execution_recovery,
    interrupt_undelivered_execution_for_dispatch, lane_gate_wait_ms, launch_single_task,
    record_delivery_refusal, record_lane_warm_start,
};
use crate::models::{LaunchSingleTaskInput, ValidationSpec};
use rusqlite::params;

#[path = "../db/orchestration_fixture.rs"]
mod fixture;
use fixture::{backend_actor, seed_task, setup, working_execution, DISC};

#[test]
fn the_escalation_of_a_worker_that_ended_after_a_refused_delivery_says_why() {
    let conn = setup();
    let execution = working_execution(&conn, "t-escalated", 1406);
    conn.execute(
        "INSERT INTO messages
         (id, discussion_id, role, content, timestamp, sort_order, received_at)
         VALUES ('message-refused', ?1, 'User', 'go', ?2, 1, ?2)",
        params![DISC, chrono::Utc::now().to_rfc3339()],
    )
    .unwrap();
    crate::db::agent_dispatch::enqueue_for_latest_user(
        &conn,
        crate::db::agent_dispatch::NewLatestUserDispatch {
            id: "dispatch-refused",
            discussion_id: DISC,
            dedupe_key: "message:message-refused",
            agent_override: None,
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )
    .unwrap();
    attach_execution_dispatch(&conn, &execution.id, "dispatch-refused").unwrap();
    let refusal = "task Definition of Done changed since this execution was launched";
    record_delivery_refusal(&conn, &execution.id, 1, refusal, &backend_actor()).unwrap();

    let interrupted = interrupt_undelivered_execution_for_dispatch(
        &conn,
        "dispatch-refused",
        "worker_completed_without_delivery",
        &backend_actor(),
    )
    .unwrap()
    .expect("the worker ended without a delivery");
    assert_eq!(interrupted.delivery_refusal.as_deref(), Some(refusal));

    let recovery = get_execution_recovery(&conn, &execution.id)
        .unwrap()
        .unwrap();
    assert!(
        recovery
            .recovery_reason
            .starts_with("worker_completed_without_delivery"),
        "readers keep matching on the reason code: {}",
        recovery.recovery_reason
    );
    assert!(
        recovery
            .recovery_reason
            .contains("Definition of Done changed"),
        "{}",
        recovery.recovery_reason
    );

    let detail = crate::api::orchestration::execution_detail(&conn, &execution.id).unwrap();
    assert_eq!(
        detail.last_delivery_refusal.as_deref(),
        Some(refusal),
        "task_exec_status carries the refusal"
    );
}

/// KT-1727 — a warm-start record whose first build waited `queued_ms` for a slot.
fn gate_waited(queued_ms: u64) -> crate::core::task_worker_lane_warm::WarmStartRecord {
    use crate::core::task_worker_lane_warm::{FirstBuild, SeedOutcome, WarmStartRecord};
    WarmStartRecord {
        lock_hash: None,
        seed: SeedOutcome::AlreadyPresent,
        build_jobs: 2,
        first_build: FirstBuild::Succeeded {
            duration_ms: 60_000,
        },
        queued_ms,
        provision_ms: None,
        seed_ms: None,
        crates: Vec::new(),
        skipped_by_validations: None,
        warm_plan: None,
        integration_seed: None,
        seed_portability: None,
        relocation: None,
        relocation_status: None,
    }
}

/// KT-1727 — the phases cargo printed for each validation are journalled on the
/// execution, and its status says where the build time went: the build gate
/// (every warm-up), the first Kronn validation result and the latest candidate's validations.
#[test]
fn kt1727_validation_phases_and_the_gate_wait_reach_the_execution_status() {
    use crate::api::orchestration::{
        compact_execution_status, execution_detail, record_validation_result, ValidationResult,
    };
    use crate::models::BuildMeasure;
    let conn = setup();
    seed_task(&conn, "t1", 1);
    let id = launch_single_task(
        &conn,
        &LaunchSingleTaskInput::new("t1", DISC),
        &backend_actor(),
    )
    .unwrap()
    .execution
    .id;
    let none = execution_detail(&conn, &id).unwrap();
    assert_eq!(none.build_timing, None, "nothing measured yet");

    // A resumed execution warms twice: both waits count.
    for queued_ms in [1_000, 2_500] {
        record_lane_warm_start(&conn, &id, &gate_waited(queued_ms), &backend_actor()).unwrap();
    }
    let spec = |command: &str| ValidationSpec {
        command: command.into(),
        quick_exec_id: None,
        timeout_secs: None,
    };
    let result = |build: Option<BuildMeasure>| ValidationResult {
        exit_code: Some(0),
        duration_ms: 100_000,
        output: "ok".into(),
        build,
    };
    let measure = |build_ms, test_ms, local, deps| BuildMeasure {
        build_ms: Some(build_ms),
        test_ms,
        local_crates_compiled: local,
        dependencies_compiled: deps,
    };
    let older = record_validation_result(
        &conn,
        &id,
        "aaa",
        &spec("cargo test --lib x"),
        &result(Some(measure(600_000, Some(1_000), 9, 300))),
    )
    .unwrap();
    let clippy = record_validation_result(
        &conn,
        &id,
        "bbb",
        &spec("cargo clippy"),
        &result(Some(measure(10_000, None, 1, 0))),
    )
    .unwrap();
    record_validation_result(&conn, &id, "bbb", &spec("pnpm tsc"), &result(None)).unwrap();
    record_validation_result(
        &conn,
        &id,
        "bbb",
        &spec("cargo test --lib x"),
        &result(Some(measure(60_000, Some(29_600), 2, 3))),
    )
    .unwrap();

    let detail = execution_detail(&conn, &id).unwrap();
    let timing = detail.build_timing.clone().expect("measured");
    assert_eq!(timing.gate_wait_ms, Some(3_500));
    // The first result that ran tests is the older candidate's.
    let launched = detail.lineage.execution.created_at;
    assert_eq!(
        timing.first_test_result_ms,
        Some((older.created_at - launched).num_milliseconds().max(0) as u64)
    );
    // A run cargo printed nothing for (`pnpm tsc`) has no measure.
    let measured: Vec<&str> = timing
        .validations
        .iter()
        .map(|run| run.validation_run_id.as_str())
        .collect();
    assert_eq!(measured.len(), 3);
    assert_eq!(measured[1], clippy.id);
    assert_eq!(
        timing.latest_validations,
        Some(BuildMeasure {
            build_ms: Some(70_000),
            test_ms: Some(29_600),
            local_crates_compiled: 3,
            dependencies_compiled: 3,
        })
    );

    let line = compact_execution_status(&detail, None)
        .build_timing
        .expect("the compact status says it");
    assert!(
        line.starts_with("gate wait 3.5 s; first Kronn validation result "),
        "{line}"
    );
    assert!(
        line.ends_with(
            "; validations: build 1 min 10 s, tests 29.6 s, \
             3 dependencies compiled or checked (3 local crates)"
        ),
        "{line}"
    );

    // An odd wait saturates the sum instead of failing the status.
    record_lane_warm_start(&conn, &id, &gate_waited(u64::MAX), &backend_actor()).unwrap();
    assert_eq!(lane_gate_wait_ms(&conn, &id).unwrap(), Some(u64::MAX));
    assert!(execution_detail(&conn, &id).is_ok());
}
