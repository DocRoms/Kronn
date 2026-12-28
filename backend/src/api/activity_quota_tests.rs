use super::*;

fn paused(conn: &Connection) -> ActivityRow {
    let mut result = overview(conn, &[]);
    assert!(
        result.unavailable_sources.is_empty(),
        "{:?}",
        result.unavailable_sources
    );
    assert_eq!(result.rows.len(), 1);
    let row = result.rows.pop().unwrap();
    assert_eq!(row.state, ActivityState::Paused);
    assert!(!row.stalled);
    assert_eq!(row.compartment, ActivityCompartment::Running);
    row
}

#[test]
fn retry_only_the_refused_room_target_and_drop_it_on_retry() {
    let conn = db();
    seed_discussion(&conn, "d", "Room", Some("p1"));
    seed_job(&conn, "j", "d", "Failed", 20, None);
    conn.execute(
        "UPDATE agent_dispatch_jobs SET failure_kind='quota_exhausted',
        chain_prompt_ids_json='[\"complete\",\"remaining\"]', next_chain_index=1,
        last_error='private HTTP 429 Retry-After: 1800', agent_override_json='\"Codex\"'",
        [],
    )
    .unwrap();
    seed_job(&conn, "other", "d", "Failed", 15, None);
    conn.execute(
        "UPDATE agent_dispatch_jobs SET last_error='unrelated outage' WHERE id='other'",
        [],
    )
    .unwrap();
    let row = paused(&conn);
    assert_eq!(row.actions[0].kind, ActivityActionKind::Resume);
    assert_eq!(row.actions[0].args["dispatch_id"], "j");
    assert!(!serde_json::to_string(&row).unwrap().contains("private"));
    let quota = row.quota.unwrap();
    assert_eq!(quota.provider.as_deref(), Some("Codex"));
    assert_eq!(quota.reset_at, Some(now() + Duration::minutes(10)));
    let (retry, _) =
        crate::db::agent_dispatch::enqueue_retry(&conn, "d", "j", "key", "new").unwrap();
    assert_eq!(retry.trigger_message_id, "m-d");
    assert_eq!(retry.chain_prompt_ids, ["remaining"]);
    assert_eq!(retry.agent_override, Some(crate::models::AgentType::Codex));
    assert!(overview(&conn, &[]).rows.is_empty());
}

#[test]
fn an_old_refused_reply_leaves_the_list_unless_its_reset_is_recent_or_ahead() {
    let conn = db();
    seed_discussion(&conn, "d", "Room", Some("p1"));
    seed_job(&conn, "j", "d", "Failed", 20, None);
    let listed = |hours: i64, error: &str| {
        conn.execute(
            "UPDATE agent_dispatch_jobs SET failure_kind='quota_exhausted', last_error=?1, updated_at=?2",
            params![error, at(hours * 60)],
        )
        .unwrap();
        overview(&conn, &[]).rows.len()
    };
    assert_eq!(listed(23, "HTTP 429"), 1);
    assert_eq!(listed(25, "HTTP 429"), 0);
    // Refused 3 days ago: a reset 4 days after the refusal is still ahead.
    assert_eq!(listed(72, "HTTP 429 Retry-After: 345600"), 1);
    assert_eq!(listed(72, "HTTP 429 Retry-After: 3600"), 0);
}

fn worker(status: &str, dispatch: &str) -> Connection {
    let conn = db();
    seed_discussion(&conn, "sub", "Worker", Some("p1"));
    seed_execution(&conn, "e", 12, status, Some("sub"));
    seed_job(&conn, "j", "sub", dispatch, 20, None);
    conn.execute("UPDATE task_executions SET dispatch_job_id='j', worker_agent_type='Codex', worker_target_kind='agent',
              worker_model='model-a' WHERE id='e'",[]).unwrap();
    conn
}

#[test]
fn advance_only_a_current_short_wait_once_without_enqueuing_a_second_copy() {
    let conn = worker("Working", "Pending");
    conn.execute(
        "UPDATE agent_dispatch_jobs SET last_error='rate_limit_wait: redispatch', available_at=?1",
        [at(-2)],
    )
    .unwrap();
    let row = paused(&conn);
    assert_eq!(row.wake_at, Some(now() + Duration::minutes(2)));
    assert_eq!(row.actions[0].kind, ActivityActionKind::ResumeNow);
    assert_eq!(row.actions[1].kind, ActivityActionKind::Cancel);
    assert!(quota::prepare_worker(&conn, "old", "j").is_err());
    assert!(matches!(
        quota::prepare_worker(&conn, "e", "j").unwrap(),
        quota::WorkerWake::Advanced
    ));
    assert!(quota::prepare_worker(&conn, "e", "j").is_err());
    let result = overview(&conn, &[]);
    assert_eq!(result.rows.len(), 1);
    assert_eq!(result.rows[0].state, ActivityState::Queued);
    assert!(result.rows[0].quota.is_none());
}

#[test]
fn an_escalation_is_one_worker_even_with_a_failed_discussion_turn() {
    let conn = worker("Escalated", "Failed");
    conn.execute(
        "UPDATE agent_dispatch_jobs SET failure_kind='quota_exhausted'",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO task_execution_recovery (task_execution_id,recovery_action,
        recovery_reason,last_activity_at,updated_at)
        VALUES ('e','await_human','quota_exhausted:Codex',?1,?1)",
        [at(10)],
    )
    .unwrap();
    let row = paused(&conn);
    assert_eq!(row.id, "task_executions:e");
    assert_eq!(row.actions[0].args["dispatch_id"], "j");
    let quota = row.quota.unwrap();
    assert!(quota.rechecking);
    assert_eq!(quota.model.as_deref(), Some("model-a"));
    assert!(quota::prepare_worker(&conn, "e", "stale").is_err());
    let quota::WorkerWake::Reassign(selection) = quota::prepare_worker(&conn, "e", "j").unwrap()
    else {
        panic!("expected reassignment")
    };
    assert_eq!(selection.target.agent_type, crate::models::AgentType::Codex);
    assert_eq!(selection.model, quota.model);
    conn.execute(
        "UPDATE task_execution_recovery SET recovery_reason='other'",
        [],
    )
    .unwrap();
    assert!(quota::prepare_worker(&conn, "e", "j").is_err());
    assert!(overview(&conn, &[]).rows.is_empty());
}

#[test]
fn the_latest_interrupted_audit_resumes_failed_steps_only() {
    let conn = db();
    conn.execute(
        "INSERT INTO audit_runs (id,project_id,kind,agent_type,started_at,status)
            VALUES ('a','p1','Full','ClaudeCode',?1,'Interrupted')",
        [at(20)],
    )
    .unwrap();
    conn.execute("INSERT INTO audit_run_steps (audit_run_id,step_index,file_label,started_at,ended_at,cli_success,step_warning)
         VALUES ('a',2,'audit.md',?1,?1,0,'Provider rate limit exceeded (reset at 2026-11-10T14:00:00Z)')",[at(10)]).unwrap();
    let row = paused(&conn);
    assert_eq!(row.actions[0].kind, ActivityActionKind::Resume);
    assert_eq!(row.actions[0].args["run_id"], "a");
    assert_eq!(row.detail.as_deref(), Some("audit.md"));
    let quota = row.quota.unwrap();
    assert_eq!(quota.provider.as_deref(), Some("Claude Code"));
    assert_eq!(quota.reset_at, Some(now() + Duration::hours(2)));
    let active = overview(&conn, &[audit("p1", "running", None)]);
    assert_eq!(active.rows.len(), 1);
    assert_eq!(active.rows[0].state, ActivityState::Running);
    conn.execute("UPDATE audit_run_steps SET accepted_at=?1", [at(1)])
        .unwrap();
    assert!(overview(&conn, &[]).rows.is_empty());
}

#[test]
fn a_mirrored_child_names_the_leaf_but_only_resumes_the_parent() {
    let conn = db();
    seed_workflow(&conn);
    seed_run(&conn, "parent", "WaitingQuota", None);
    seed_run(&conn, "child", "WaitingQuota", Some("parent"));
    conn.execute(
        r#"UPDATE workflows SET steps_json='[{"name":"Review","step_type":{"type":"SubWorkflow"}},
        {"name":"Leaf","agent":"Codex"}]' "#,
        [],
    )
    .unwrap();
    conn.execute("UPDATE workflow_runs SET step_results_json=json_set(step_results_json,'$[0].child_run_id','child')
        WHERE id='parent'",[]).unwrap();
    conn.execute("UPDATE workflow_runs SET step_results_json=json_set(step_results_json,'$[0].step_name','Leaf',
        '$[0].step_agent','Codex','$[0].step_model','model-b') WHERE id='child'",[]).unwrap();
    let row = paused(&conn);
    assert_eq!(row.actions[0].args["run_id"], "parent");
    assert_eq!(row.actions[0].kind, ActivityActionKind::ResumeNow);
    let quota = row.quota.unwrap();
    assert_eq!(quota.provider.as_deref(), Some("Codex"));
    assert_eq!(quota.model.as_deref(), Some("model-b"));
    assert_eq!(quota.reset_at, Some(now() + Duration::hours(2)));
    assert_ne!(quota.reset_at, row.wake_at);
}

#[test]
fn a_parked_workflow_distinguishes_probes_from_manual_resume() {
    let conn = db();
    seed_workflow(&conn);
    seed_run(&conn, "run", "WaitingQuota", None);
    conn.execute(
        r#"UPDATE workflows SET steps_json='[{"name":"Review","agent":"ClaudeCode"}]'"#,
        [],
    )
    .unwrap();
    for (parked, checking, kind) in [
        ("no_reset_time", true, ActivityActionKind::ResumeNow),
        ("too_many_attempts", false, ActivityActionKind::Resume),
    ] {
        conn.execute(
            "UPDATE workflow_runs SET step_results_json=json_set(step_results_json,
            '$[0].step_agent','ClaudeCode','$[0].step_model','model-c',
            '$[0].quota_wait.reset_at',NULL,'$[0].quota_wait.wake_at',NULL,
            '$[0].quota_wait.parked',?1)",
            [parked],
        )
        .unwrap();
        let row = paused(&conn);
        assert_eq!(row.actions[0].kind, kind);
        assert_eq!(row.actions[0].args["run_id"], "run");
        let facts = row.quota.unwrap();
        assert_eq!(facts.provider.as_deref(), Some("Claude Code"));
        assert_eq!(facts.model.as_deref(), Some("model-c"));
        assert_eq!(facts.rechecking, checking);
    }
}

#[test]
fn an_interrupted_worker_without_fallback_uses_its_pending_resume() {
    let conn = worker("Interrupted", "Failed");
    conn.execute(
        "INSERT INTO task_execution_recovery (task_execution_id,recovery_action,recovery_reason,
        last_activity_at,updated_at) VALUES ('e','resume_worker','failed',?1,?1)",
        [at(20)],
    )
    .unwrap();
    conn.execute("UPDATE agent_dispatch_jobs SET last_error='task worker refused by its provider: failure_kind=rate_limit; announced reset 2026-11-10 14:30 UTC; no fallback link took it over.'",[]).unwrap();
    let row = paused(&conn);
    assert_eq!(row.actions[0].kind, ActivityActionKind::Resume);
    assert!(row.wake_at.is_none());
    let quota = row.quota.unwrap();
    assert!(!quota.rechecking);
    assert_eq!(quota.reset_at, Some(now() + Duration::minutes(150)));
    assert!(matches!(
        quota::prepare_worker(&conn, "e", "j").unwrap(),
        quota::WorkerWake::Resume
    ));
    conn.execute("UPDATE task_execution_recovery SET pending=0", [])
        .unwrap();
    assert!(quota::prepare_worker(&conn, "e", "j").is_err());
    assert!(overview(&conn, &[]).rows.is_empty());
}

#[test]
fn an_all_refused_workflow_batch_resumes_only_through_its_parent() {
    let conn = db();
    seed_workflow(&conn);
    seed_run(&conn, "parent", "WaitingQuota", None);
    seed_run(&conn, "batch", "Failed", Some("parent"));
    seed_discussion(&conn, "item", "Item", Some("p1"));
    seed_job(&conn, "j", "item", "Failed", 20, None);
    conn.execute(
        "UPDATE agent_dispatch_jobs SET group_id='batch',failure_kind='quota_exhausted'",
        [],
    )
    .unwrap();
    conn.execute("UPDATE discussions SET workflow_run_id='batch',agent='Codex',model='item-model' WHERE id='item'",[]).unwrap();
    conn.execute(r#"UPDATE workflow_runs SET step_results_json=json_set(step_results_json,'$[0].output','{"data":{"batch_run_id":"batch"}}')
        WHERE id='parent'"#,[]).unwrap();
    let row = paused(&conn);
    assert_eq!(row.actions[0].args["run_id"], "parent");
    let quota = row.quota.unwrap();
    assert_eq!(quota.provider.as_deref(), Some("Codex"));
    assert_eq!(quota.model.as_deref(), Some("item-model"));
}

#[test]
fn http_rate_limit_card_controls_the_retry_warning_and_ages_from_its_reset() {
    let conn = db();
    seed_discussion(&conn, "d", "Room", Some("p1"));
    seed_job(&conn, "j", "d", "Failed", 26 * 60, None);
    conn.execute(
        "UPDATE agent_dispatch_jobs SET last_error='agent finished without a durable reply'",
        [],
    )
    .unwrap();
    let card = |job: &str, rounds: u64, status: u16| {
        let payload = serde_json::json!({"kind":"agent_error","retry_dispatch_id":job,"status":status,
            "tool_rounds":rounds,"summary":"Interrupted · Retry-After 10800 s","detail":"private"});
        conn.execute("INSERT OR REPLACE INTO messages
            (id,discussion_id,role,content,timestamp,sort_order,agent_dispatch_job_id,agent_type,model)
            VALUES ('card','d','System',?1,?2,2,'j','LiteLlm','m')",
            params![format!("[kronn:agent-error]\n{payload}"),at(26*60)]).unwrap();
    };
    card("j", 2, 429);
    let row = paused(&conn);
    assert_eq!(row.actions[0].args["tool_rounds"], "2");
    assert!(!serde_json::to_string(&row).unwrap().contains("private"));
    assert_eq!(
        row.quota.unwrap().reset_at,
        Some(now() - Duration::hours(23))
    );
    conn.execute(
        "UPDATE agent_dispatch_jobs SET updated_at=?1",
        [at(28 * 60)],
    )
    .unwrap();
    assert!(overview(&conn, &[]).rows.is_empty());
    conn.execute("UPDATE agent_dispatch_jobs SET updated_at=?1", [at(10)])
        .unwrap();
    card("j", 0, 429);
    assert_eq!(paused(&conn).actions[0].args["tool_rounds"], "0");
    card("j", 0, 500);
    assert!(overview(&conn, &[]).rows.is_empty());
    card("other", 0, 429);
    assert!(overview(&conn, &[]).rows.is_empty());
    conn.execute(
        "UPDATE agent_dispatch_jobs SET failure_kind='quota_exhausted'",
        [],
    )
    .unwrap();
    for content in [Some("[kronn:agent-error]\n{bad"), None] {
        if let Some(value) = content {
            conn.execute("UPDATE messages SET content=?1 WHERE id='card'", [value])
                .unwrap();
        } else {
            conn.execute("DELETE FROM messages WHERE id='card'", [])
                .unwrap();
        }
        assert!(!paused(&conn).actions[0].args.contains_key("tool_rounds"));
    }
}
