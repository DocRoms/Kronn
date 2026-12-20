//! KT-1777 — a worker whose CLI reports its provider unreachable, confirmed by a
//! probe, is parked for the network; only the queued workers of that endpoint
//! wait; each parked execution resumes through the real `/resume`.

use super::finish_dispatch_turn;
use super::network_outage::network_outage_tick;
use crate::core::network_outage::{Endpoint, ProbeOutcome, MAX_HOLD, PARK_NOTICE_DEBOUNCE};
use crate::core::room_lang::RoomLang;
use crate::models::{AgentType, MessageTargetKind, TaskExecutionStatus};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PARENT: &str = "d-net-parent";

fn actor() -> crate::models::PlanningActor {
    crate::models::PlanningActor {
        kind: crate::models::PlanningActorKind::Backend,
        id: Some("orchestrator".into()),
        session_id: None,
        source_message_id: None,
        token_declared: false,
    }
}

fn agent_of(db_name: &str) -> AgentType {
    crate::db::orchestration::agent_type_from_db(db_name).unwrap()
}

/// A `Working` execution `n` of `agent` in its own child room, its managed
/// worktree at `worktree`, whose worker dispatch `job-net-n` is queued (attached
/// at enqueue, as a launch does) and claimed when `claimed`.
fn worker(
    conn: &rusqlite::Connection,
    n: u32,
    agent: &str,
    worktree: &std::path::Path,
    claimed: bool,
) -> anyhow::Result<(String, Option<crate::db::agent_dispatch::AgentDispatchJob>)> {
    let now = chrono::Utc::now().to_rfc3339();
    let child = format!("d-net-child-{n}");
    // One worktree per execution: a checkout is declared by one room only.
    let worktree = worktree.join(n.to_string());
    std::fs::create_dir_all(&worktree)?;
    conn.execute(
        "INSERT OR IGNORE INTO projects (id, name, path, created_at, updated_at)
         VALUES ('p-net', 'net', ?1, ?2, ?2)",
        rusqlite::params![worktree.to_string_lossy(), now],
    )?;
    conn.execute(
        "INSERT OR IGNORE INTO discussions (id, title, agent, project_id, created_at, updated_at)
         VALUES (?1, 'Parent', 'ClaudeCode', 'p-net', ?2, ?2)",
        rusqlite::params![PARENT, now],
    )?;
    conn.execute(
        "INSERT INTO discussions (id, title, agent, project_id, created_at, updated_at)
         VALUES (?1, 'Child', ?2, 'p-net', ?3, ?3)",
        rusqlite::params![child, agent, now],
    )?;
    conn.execute(
        "INSERT INTO planning_tasks (id, task_number, title, status, created_at, updated_at)
         VALUES (?1, ?2, 'Net', 'todo', ?3, ?3)",
        rusqlite::params![format!("t-net-{n}"), 9700 + n, now],
    )?;
    let mut launch = crate::models::LaunchSingleTaskInput::new(format!("t-net-{n}"), PARENT);
    launch.worker_agent_type = Some(agent.into());
    launch.worker_target_kind = Some(MessageTargetKind::Agent);
    let execution =
        crate::db::orchestration::launch_single_task(conn, &launch, &actor())?.execution;
    for status in [
        TaskExecutionStatus::Provisioning,
        TaskExecutionStatus::Working,
    ] {
        crate::db::orchestration::transition_execution(
            conn,
            &execution.id,
            status,
            &actor(),
            serde_json::json!({}),
        )?;
    }
    crate::db::orchestration::set_execution_sub_discussion(conn, &execution.id, &child)?;
    let path = worktree.to_string_lossy();
    crate::db::discussion_workspaces::upsert_managed(
        conn,
        &execution.id,
        &child,
        PARENT,
        Some(&format!("t-net-{n}")),
        "p-net",
        &path,
        &path,
        &format!("kronn/net-{n}"),
        "0000000000000000000000000000000000000000",
        "0000000000000000000000000000000000000000",
    )?;
    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order, received_at)
         VALUES (?1, ?2, 'User', 'go', ?3, 1, ?3)",
        rusqlite::params![format!("u-net-{n}"), child, now],
    )?;
    // The next message of the room takes the next place.
    conn.execute(
        "UPDATE discussions SET next_message_seq = 2, message_count = 1 WHERE id = ?1",
        [&child],
    )?;
    let job_id = format!("job-net-{n}");
    crate::db::agent_dispatch::enqueue_for_latest_user(
        conn,
        crate::db::agent_dispatch::NewLatestUserDispatch {
            id: &job_id,
            discussion_id: &child,
            dedupe_key: &format!("message:u-net-{n}"),
            agent_override: Some(&agent_of(agent)),
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )?;
    crate::db::orchestration::attach_execution_dispatch(conn, &execution.id, &job_id)?;
    let job = if claimed {
        crate::db::agent_dispatch::claim(conn, &job_id)?
    } else {
        None
    };
    Ok((execution.id, job))
}

struct Fixture {
    state: crate::AppState,
    executions: Vec<String>,
    jobs: Vec<crate::db::agent_dispatch::AgentDispatchJob>,
    worktree: tempfile::TempDir,
    probes: Arc<AtomicUsize>,
}

fn state_on(db: Arc<crate::db::Database>) -> crate::AppState {
    let mut config = crate::core::config::default_config();
    config.agents.claude_code.full_access = true;
    crate::AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(config)),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

/// Every probe of `state` answers `answer(endpoint)`; returns the probe count.
fn probe_with(
    state: &crate::AppState,
    answer: impl Fn(&Endpoint) -> ProbeOutcome + Send + Sync + 'static,
) -> Arc<AtomicUsize> {
    let count = Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    state.network_outage.set_probe(Arc::new(move |endpoint| {
        counted.fetch_add(1, Ordering::SeqCst);
        let outcome = answer(&endpoint);
        Box::pin(async move { outcome })
    }));
    count
}

/// One claimed worker per entry of `agents`, launched in that order; every
/// probe says unreachable until a test says otherwise.
async fn fixture(agents: &[&'static str]) -> Fixture {
    let worktree = tempfile::tempdir().unwrap();
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let agents: Vec<&'static str> = agents.to_vec();
    let path = worktree.path().to_path_buf();
    let (executions, jobs) = db
        .with_conn(move |conn| {
            let mut executions = Vec::new();
            let mut jobs = Vec::new();
            for (index, agent) in agents.iter().enumerate() {
                let (id, job) = worker(conn, index as u32 + 1, agent, &path, true)?;
                executions.push(id);
                jobs.push(job.expect("claimed"));
            }
            Ok((executions, jobs))
        })
        .await
        .unwrap();
    let state = state_on(db);
    let probes = probe_with(&state, |_| ProbeOutcome::Unreachable);
    Fixture {
        state,
        executions,
        jobs,
        worktree,
        probes,
    }
}

/// The settlement of a worker the stream stopped for a confirmed outage: the
/// stop record it writes, then the turn's end.
async fn stopped_for_outage(
    state: &crate::AppState,
    job: &crate::db::agent_dispatch::AgentDispatchJob,
) {
    let job_id = job.id.clone();
    state
        .db
        .with_conn(move |conn| {
            crate::db::orchestration::record_network_outage_stop(
                conn,
                &job_id,
                "Claude Code API retry 1/10 without an HTTP response (unknown)",
            )
        })
        .await
        .unwrap();
    finish_dispatch_turn(state, job.clone(), "stopped".into(), false).await;
}

async fn notices(state: &crate::AppState, prefix: &'static str) -> Vec<String> {
    state
        .db
        .with_read_conn(move |conn| {
            let mut statement = conn.prepare(
                "SELECT content FROM messages WHERE discussion_id = ?1 AND id LIKE ?2 || '%'
                 ORDER BY sort_order",
            )?;
            let rows = statement
                .query_map(rusqlite::params![PARENT, prefix], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()?;
            Ok(rows)
        })
        .await
        .unwrap()
}

async fn recovery_of(
    state: &crate::AppState,
    execution_id: &str,
) -> Option<crate::models::TaskExecutionRecovery> {
    let id = execution_id.to_string();
    state
        .db
        .with_read_conn(move |conn| crate::db::orchestration::get_execution_recovery(conn, &id))
        .await
        .unwrap()
}

async fn execution_of(state: &crate::AppState, execution_id: &str) -> crate::models::TaskExecution {
    let id = execution_id.to_string();
    state
        .db
        .with_read_conn(move |conn| crate::db::orchestration::get_task_execution(conn, &id))
        .await
        .unwrap()
        .unwrap()
}

/// The dispatcher's own scan.
async fn runnable(state: &crate::AppState) -> Vec<String> {
    super::runnable_dispatch_ids(state).await.unwrap()
}

/// Claims `id` as the dispatcher does, under the real concurrency limits.
async fn claim(state: &crate::AppState, id: &str) -> bool {
    let mut config = crate::core::config::default_config();
    config.server.max_concurrent_agents = 8;
    config.agents.claude_code.concurrency = Some(4);
    config.agents.codex.concurrency = Some(4);
    config.workers.max_concurrent_task_workers = 4;
    let limits = crate::agents::runner::dispatch_concurrency_limits(&config);
    let id = id.to_string();
    state
        .db
        .with_conn(move |conn| {
            crate::db::agent_dispatch::claim_with_limits(conn, &id, Some(&limits))
        })
        .await
        .unwrap()
        .is_some()
}

// ---- the stream: the CLI's own report, confirmed by a probe ---------------

const INIT: &str =
    r#"{"type":"system","subtype":"init","session_id":"s-net","model":"claude-fixture"}"#;
/// Captured from Claude Code 2.1.332 with its provider unreachable.
const API_RETRY: &str = r#"{"type":"system","subtype":"api_retry","attempt":1,"max_retries":10,"retry_delay_ms":519,"error_status":null,"error":"unknown","session_id":"s-net"}"#;
const DONE: &str = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","usage":{"input_tokens":1,"output_tokens":2}}"#;

fn printf(lines: &[&str]) -> String {
    lines
        .iter()
        .map(|line| format!("printf '%s\\n' '{line}'"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Runs the claimed worker `job` of `f` through the real dispatch stream, its CLI
/// a script with `body`, on the ACP route (the production default).
async fn run_worker(
    f: &Fixture,
    job: &crate::db::agent_dispatch::AgentDispatchJob,
    body: &str,
) -> Duration {
    let script_dir = tempfile::tempdir().unwrap();
    let program = crate::acp::test_support::write_fixture_script(
        script_dir.path(),
        &format!("cat >/dev/null\n{body}"),
    );
    // The first worker's worktree (see `worker`).
    let worktree = f.worktree.path().join("1");
    let work_dir = crate::agents::runner::resolve_agent_work_dir(
        Some(&worktree.to_string_lossy()),
        &worktree.to_string_lossy(),
    )
    .unwrap();
    let _route = crate::agents::runner::test_acp_routes::route(
        &work_dir,
        Arc::new(
            crate::acp::claude_adapter::ClaudeAcpAdapter::new_with_program(
                program.to_string_lossy().into_owned(),
                None,
                true,
            ),
        ),
    );
    let started = Instant::now();
    let stream = super::stream_claimed_dispatch_job(f.state.clone(), job.clone(), None).await;
    if let Some(stream) = stream {
        use axum::response::IntoResponse;
        let body = stream.into_response().into_body();
        tokio::time::timeout(
            Duration::from_secs(90),
            axum::body::to_bytes(body, 16 * 1024 * 1024),
        )
        .await
        .expect("the stream ends")
        .ok();
    }
    // The settlement runs after the stream ends: wait until it moved the
    // execution off `Working` (every case here ends without a delivery).
    let execution_id = f.executions[0].clone();
    for _ in 0..300 {
        if execution_of(&f.state, &execution_id).await.status != TaskExecutionStatus::Working {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    started.elapsed()
}

async fn outage_stop_of(f: &Fixture, job_id: &str) -> Option<String> {
    let id = job_id.to_string();
    f.state
        .db
        .with_read_conn(move |conn| {
            crate::db::orchestration::network_outage_stop_of_dispatch(conn, &id)
        })
        .await
        .unwrap()
}

/// The frames Claude Code prints when it cannot reach its provider stop the
/// worker within seconds, not after its ~3 min of retries, and park it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn a_cli_reporting_its_provider_unreachable_is_stopped_within_seconds_and_parked() {
    let _data_dir = crate::core::config::TestDataDir::new();
    let _saved = crate::core::config::test_saved_access::set(&AgentType::ClaudeCode, true);
    let f = fixture(&["ClaudeCode"]).await;
    let body = format!(
        "{}\nsleep 1\n{}\nexec sleep 120",
        printf(&[INIT, API_RETRY]),
        printf(&[API_RETRY])
    );

    let elapsed = run_worker(&f, &f.jobs[0], &body).await;

    assert!(
        elapsed < Duration::from_secs(60),
        "stopped after {elapsed:?}"
    );
    assert!(
        f.probes.load(Ordering::SeqCst) >= 1,
        "the report was probed"
    );
    assert!(outage_stop_of(&f, &f.jobs[0].id)
        .await
        .is_some_and(|report| report.contains("without an HTTP response")));
    let execution = execution_of(&f.state, &f.executions[0]).await;
    assert_eq!(execution.status, TaskExecutionStatus::Interrupted);
    let recovery = recovery_of(&f.state, &f.executions[0]).await.unwrap();
    assert_eq!(recovery.recovery_reason, "network_outage");
    assert_eq!(
        recovery.recovery_action,
        crate::models::ExecutionRecoveryAction::ResumeWorker
    );
    let parked = f
        .state
        .db
        .with_read_conn(crate::db::orchestration::list_network_outage_parked)
        .await
        .unwrap();
    assert_eq!(parked.len(), 1);
    assert_eq!(parked[0].execution_id, f.executions[0]);
}

/// Connection errors in what a tool ran, what it printed and what the model
/// wrote are the work's, not the CLI's: the run is neither stopped nor parked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn connection_errors_in_tool_input_or_output_neither_stop_nor_park_the_worker() {
    let _data_dir = crate::core::config::TestDataDir::new();
    let _saved = crate::core::config::test_saved_access::set(&AgentType::ClaudeCode, true);
    let f = fixture(&["ClaudeCode"]).await;
    let body = printf(&[
        INIT,
        r#"{"type":"assistant","message":{"model":"claude-fixture","content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"curl http://127.0.0.1:9 || echo ECONNREFUSED ENOTFOUND"}}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"curl: (7) Failed to connect: Connection refused; connect ECONNREFUSED; getaddrinfo ENOTFOUND api.anthropic.com"}]}}"#,
        r#"{"type":"stream_event","event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"The database refused: ECONNREFUSED. API Error: Cannot reach the API server (ENOTFOUND)"}}}"#,
        r#"{"type":"result","subtype":"success","is_error":true,"result":"The test fails with ENOTFOUND","usage":{"input_tokens":1,"output_tokens":2}}"#,
    ]);

    run_worker(&f, &f.jobs[0], &body).await;

    assert_eq!(f.probes.load(Ordering::SeqCst), 0, "nothing was reported");
    assert!(outage_stop_of(&f, &f.jobs[0].id).await.is_none());
    assert_ne!(
        recovery_of(&f.state, &f.executions[0])
            .await
            .map(|recovery| recovery.recovery_reason)
            .as_deref(),
        Some("network_outage")
    );
    assert!(f.state.network_outage.held(&f.executions[0]).is_none());
}

/// A report the probe does not confirm (the endpoint answers) leaves the run to
/// the CLI's own retries: it finishes, nothing is parked.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[serial_test::serial]
async fn a_report_the_probe_does_not_confirm_leaves_the_run_to_the_cli() {
    let _data_dir = crate::core::config::TestDataDir::new();
    let _saved = crate::core::config::test_saved_access::set(&AgentType::ClaudeCode, true);
    let f = fixture(&["ClaudeCode"]).await;
    let probes = probe_with(&f.state, |_| ProbeOutcome::Reachable);
    let body = printf(&[INIT, API_RETRY, DONE]);

    run_worker(&f, &f.jobs[0], &body).await;

    assert_eq!(probes.load(Ordering::SeqCst), 1);
    assert!(outage_stop_of(&f, &f.jobs[0].id).await.is_none());
    assert!(f.state.network_outage.held(&f.executions[0]).is_none());
}

/// Two reports minutes apart on an endpoint that cannot be probed are two blips:
/// the run goes on. Reports that keep coming for 2 min stop it.
#[tokio::test(start_paused = true)]
async fn blips_minutes_apart_on_an_unprobeable_endpoint_do_not_stop_the_run() {
    let f = fixture(&["OpenCode"]).await;
    let (reports, confirmed) = (
        crate::core::network_outage::TransportSignal::default(),
        crate::core::network_outage::TransportSignal::default(),
    );
    // OpenCode has no endpoint to probe.
    let watch = tokio::spawn(super::network_outage::confirm_provider_outage(
        f.state.clone(),
        "OpenCode".into(),
        reports.clone(),
        confirmed.clone(),
    ));
    let settle = || async {
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    };
    reports.report("blip one".into());
    settle().await;
    tokio::time::advance(Duration::from_secs(180)).await;
    reports.report("blip two".into());
    settle().await;
    assert_eq!(confirmed.last(), None, "two blips 3 min apart stop nothing");

    // A failure that lasts: a report every 30 s for 2 min.
    for _ in 0..5 {
        tokio::time::advance(Duration::from_secs(30)).await;
        reports.report("still failing".into());
        settle().await;
    }
    assert_eq!(confirmed.last().as_deref(), Some("still failing"));
    watch.abort();
}

/// The park notice names a checked endpoint only when its probe is trusted, and
/// otherwise the wait of the execution's own backoff step.
#[test]
fn the_park_notice_does_not_claim_a_check_it_did_not_make() {
    use crate::core::network_outage::HeldExecution;
    let entry = crate::db::orchestration::NetworkOutageParked {
        execution_id: "e".into(),
        parent_discussion_id: PARENT.into(),
        worker_agent_type: Some("ClaudeCode".into()),
        task_reference: None,
    };
    let held = |distrust_probe| HeldExecution {
        endpoint: Some(Endpoint {
            host: "api.anthropic.com".into(),
            port: 443,
            tls: true,
        }),
        backoff_step: 2,
        distrust_probe,
        ..Default::default()
    };
    let notice = |held: HeldExecution, probed| {
        super::network_outage::park_notice(RoomLang::Fr, &[&entry], |_| {
            Some((held.clone(), probed))
        })
    };
    let trusted = notice(held(false), Some(ProbeOutcome::Unreachable));
    assert!(
        trusted.contains("vérifié sur `api.anthropic.com:443`"),
        "{trusted}"
    );
    for untrusted in [
        notice(held(true), Some(ProbeOutcome::Unreachable)),
        notice(held(false), Some(ProbeOutcome::Unprobeable)),
    ] {
        assert!(!untrusted.contains("vérifié sur"), "{untrusted}");
        assert!(untrusted.contains("attente de 20 min"), "{untrusted}");
    }
}

// ---- park, hold, resume ------------------------------------------------------

/// The parks of one outage are told once per principal room, naming them all,
/// in French; the resume is told once per room with its cause.
#[tokio::test]
async fn one_park_notice_per_room_names_every_parked_execution() {
    let f = fixture(&["ClaudeCode", "ClaudeCode"]).await;
    stopped_for_outage(&f.state, &f.jobs[0]).await;
    stopped_for_outage(&f.state, &f.jobs[1]).await;
    assert!(
        f.state.network_outage.held(&f.executions[1]).is_some(),
        "parked by the settlement"
    );
    let t0 = Instant::now();

    network_outage_tick(&f.state, t0).await;
    assert!(
        notices(&f.state, "orch-network-outage-park:")
            .await
            .is_empty(),
        "the notice waits for the other parks of the outage"
    );
    network_outage_tick(&f.state, t0 + PARK_NOTICE_DEBOUNCE).await;
    network_outage_tick(&f.state, t0 + PARK_NOTICE_DEBOUNCE + Duration::from_secs(5)).await;
    let parks = notices(&f.state, "orch-network-outage-park:").await;
    if parks.is_empty() {
        let parked = f
            .state
            .db
            .with_read_conn(crate::db::orchestration::list_network_outage_parked)
            .await
            .unwrap();
        panic!(
            "no park notice; parked {parked:?}; held {:?}; due rooms {:?}",
            f.state.network_outage.held(&f.executions[0]),
            f.state
                .network_outage
                .rooms_to_announce(t0 + PARK_NOTICE_DEBOUNCE)
        );
    }
    assert_eq!(parks.len(), 1, "{parks:?}");
    assert!(
        parks[0].starts_with("**Panne réseau — 2 exécution(s) en attente**"),
        "{}",
        parks[0]
    );
    assert!(
        parks[0].contains("KT-9701") && parks[0].contains("KT-9702"),
        "{}",
        parks[0]
    );
    assert!(
        parks[0].contains("Vous n'avez rien à faire"),
        "{}",
        parks[0]
    );

    probe_with(&f.state, |_| ProbeOutcome::Reachable);
    network_outage_tick(&f.state, t0 + Duration::from_secs(90)).await;
    let resumes = notices(&f.state, "orch-network-outage-resume:").await;
    assert_eq!(resumes.len(), 1, "{resumes:?}");
    assert!(
        resumes[0].starts_with("**Panne réseau terminée — 2 exécution(s) reprise(s)**"),
        "{}",
        resumes[0]
    );
    assert!(resumes[0].contains("le fournisseur répond de nouveau"));
}

/// An Anthropic outage holds a queued Claude worker, not a Codex worker nor a
/// room turn; a parked Codex execution resumed meanwhile really dispatches.
#[tokio::test]
async fn an_anthropic_outage_holds_only_the_queued_claude_workers() {
    let f = fixture(&["ClaudeCode", "Codex"]).await;
    stopped_for_outage(&f.state, &f.jobs[0]).await;
    stopped_for_outage(&f.state, &f.jobs[1]).await;
    let path = f.worktree.path().to_path_buf();
    f.state
        .db
        .with_conn(move |conn| {
            worker(conn, 3, "ClaudeCode", &path, false)?;
            worker(conn, 4, "Codex", &path, false)?;
            let now = chrono::Utc::now().to_rfc3339();
            conn.execute(
                "INSERT INTO discussions (id, title, agent, created_at, updated_at)
                 VALUES ('d-net-room', 'Room', 'ClaudeCode', ?1, ?1)",
                [&now],
            )?;
            conn.execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES ('u-net-room', 'd-net-room', 'User', 'hi', ?1, 1, ?1)",
                [&now],
            )?;
            conn.execute(
                "UPDATE discussions SET next_message_seq = 2, message_count = 1
                 WHERE id = 'd-net-room'",
                [],
            )?;
            crate::db::agent_dispatch::enqueue_for_latest_user(
                conn,
                crate::db::agent_dispatch::NewLatestUserDispatch {
                    id: "job-net-room",
                    discussion_id: "d-net-room",
                    dedupe_key: "message:u-net-room",
                    agent_override: Some(&AgentType::ClaudeCode),
                    chain_prompt_ids: &[],
                    batch_item: None,
                    group_id: None,
                    group_concurrency_limit: None,
                },
            )?;
            Ok(())
        })
        .await
        .unwrap();
    probe_with(&f.state, |endpoint| {
        if endpoint.host == "api.anthropic.com" {
            ProbeOutcome::Unreachable
        } else {
            ProbeOutcome::Reachable
        }
    });

    network_outage_tick(&f.state, Instant::now()).await;

    assert_eq!(
        f.state.network_outage.held_agents(),
        vec!["ClaudeCode".to_string()]
    );
    let ids = runnable(&f.state).await;
    assert!(!ids.contains(&"job-net-3".to_string()), "{ids:?}");
    assert!(ids.contains(&"job-net-4".to_string()), "{ids:?}");
    assert!(ids.contains(&"job-net-room".to_string()), "{ids:?}");
    // The Codex execution answered its probe: resumed through `/resume`, on a
    // new dispatch the dispatcher can claim.
    let codex = execution_of(&f.state, &f.executions[1]).await;
    assert_eq!(codex.status, TaskExecutionStatus::Working);
    let resumed_job = codex.dispatch_job_id.expect("a new worker dispatch");
    assert_ne!(resumed_job, f.jobs[1].id);
    assert!(ids.contains(&resumed_job), "{ids:?}");
    assert_eq!(
        execution_of(&f.state, &f.executions[0]).await.status,
        TaskExecutionStatus::Interrupted
    );
}

/// The resume of a Claude execution forced by the cap dispatches even though
/// its provider is still held.
#[tokio::test]
async fn a_resume_at_the_cap_dispatches_through_its_own_providers_hold() {
    let f = fixture(&["ClaudeCode", "ClaudeCode"]).await;
    stopped_for_outage(&f.state, &f.jobs[0]).await;
    stopped_for_outage(&f.state, &f.jobs[1]).await;
    let t0 = Instant::now();
    network_outage_tick(&f.state, t0).await;
    // The second one is parked later: still held when the first reaches the cap.
    f.state.network_outage.mark_parked(
        &f.executions[1],
        Some("ClaudeCode".into()),
        PARENT,
        t0 + Duration::from_secs(600),
    );

    network_outage_tick(&f.state, t0 + MAX_HOLD).await;

    let resumed = execution_of(&f.state, &f.executions[0]).await;
    assert_eq!(resumed.status, TaskExecutionStatus::Working);
    assert_eq!(
        f.state.network_outage.held_agents(),
        vec!["ClaudeCode".to_string()]
    );
    let ids = runnable(&f.state).await;
    assert!(ids.contains(&resumed.dispatch_job_id.unwrap()), "{ids:?}");
    let resumes = notices(&f.state, "orch-network-outage-resume:").await;
    assert!(
        resumes[0].contains("ne répond toujours pas"),
        "{}",
        resumes[0]
    );
}

/// An older Claude worker held by an Anthropic outage never stands in the
/// claim's oldest-worker-first line: a resumed Codex execution, a Codex launch
/// queued after it and a Claude execution resumed at the cap are all claimed.
#[tokio::test]
async fn a_held_worker_never_blocks_the_claim_of_a_younger_one() {
    let f = fixture(&["ClaudeCode", "Codex", "ClaudeCode"]).await;
    for job in &f.jobs {
        stopped_for_outage(&f.state, job).await;
    }
    let path = f.worktree.path().to_path_buf();
    f.state
        .db
        .with_conn(move |conn| {
            worker(conn, 4, "ClaudeCode", &path, false)?;
            worker(conn, 5, "Codex", &path, false)?;
            Ok(())
        })
        .await
        .unwrap();
    probe_with(&f.state, |endpoint| {
        if endpoint.host == "api.anthropic.com" {
            ProbeOutcome::Unreachable
        } else {
            ProbeOutcome::Reachable
        }
    });
    let t0 = Instant::now();
    network_outage_tick(&f.state, t0).await;
    // The third is parked later: Claude is still held when the first reaches the cap.
    f.state.network_outage.mark_parked(
        &f.executions[2],
        Some("ClaudeCode".into()),
        PARENT,
        t0 + Duration::from_secs(600),
    );
    network_outage_tick(&f.state, t0 + MAX_HOLD).await;
    assert_eq!(
        f.state.network_outage.held_agents(),
        vec!["ClaudeCode".to_string()]
    );
    let codex_resumed = execution_of(&f.state, &f.executions[1])
        .await
        .dispatch_job_id
        .unwrap();
    let claude_resumed = execution_of(&f.state, &f.executions[0])
        .await
        .dispatch_job_id
        .unwrap();

    let ids = runnable(&f.state).await;
    assert!(!ids.contains(&"job-net-4".to_string()), "{ids:?}");
    // Creation order, the one the claim enforces; each is younger than job-net-4.
    for id in ["job-net-5".to_string(), codex_resumed, claude_resumed] {
        assert!(ids.contains(&id), "{id} listed: {ids:?}");
        assert!(claim(&f.state, &id).await, "{id} claimed");
    }
    assert!(!claim(&f.state, "job-net-4").await, "the held one is not");
}

/// A held dispatch is moved out of the due window once, not on every scan: the
/// dispatcher re-scans every 25 ms while a due job cannot be claimed.
#[tokio::test]
async fn back_to_back_scans_defer_a_held_dispatch_once() {
    let f = fixture(&["ClaudeCode"]).await;
    stopped_for_outage(&f.state, &f.jobs[0]).await;
    let path = f.worktree.path().to_path_buf();
    f.state
        .db
        .with_conn(move |conn| worker(conn, 2, "ClaudeCode", &path, false))
        .await
        .unwrap();
    network_outage_tick(&f.state, Instant::now()).await;
    assert_eq!(
        f.state.network_outage.held_agents(),
        vec!["ClaudeCode".to_string()]
    );
    let available_at = || async {
        f.state
            .db
            .with_read_conn(|conn| {
                Ok(conn.query_row(
                    "SELECT available_at FROM agent_dispatch_jobs WHERE id = 'job-net-2'",
                    [],
                    |row| row.get::<_, String>(0),
                )?)
            })
            .await
            .unwrap()
    };
    let queued = available_at().await;
    assert!(!runnable(&f.state).await.contains(&"job-net-2".to_string()));
    let deferred = available_at().await;
    assert!(deferred > queued, "{deferred} after {queued}");
    assert!(!runnable(&f.state).await.contains(&"job-net-2".to_string()));
    assert_eq!(
        available_at().await,
        deferred,
        "the second scan writes nothing"
    );
}

/// A parked execution survives a restart as a pending `resume_worker` for the
/// network (not a human gate), and the monitor of the new backend resumes it.
#[tokio::test]
async fn a_parked_execution_survives_a_restart_and_is_resumed_by_the_tick() {
    let f = fixture(&["ClaudeCode"]).await;
    stopped_for_outage(&f.state, &f.jobs[0]).await;

    // A new backend on the same database: nothing in memory.
    let restarted = state_on(f.state.db.clone());
    let probes = probe_with(&restarted, |_| ProbeOutcome::Unreachable);
    let report = crate::api::orchestration::reconcile_at_boot_with_agents(
        &restarted,
        &[AgentType::ClaudeCode, AgentType::Codex],
    )
    .await;
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    assert_eq!(
        execution_of(&restarted, &f.executions[0]).await.status,
        TaskExecutionStatus::Interrupted
    );
    let recovery = recovery_of(&restarted, &f.executions[0]).await.unwrap();
    assert_eq!(
        recovery.recovery_action,
        crate::models::ExecutionRecoveryAction::ResumeWorker
    );
    assert_eq!(recovery.recovery_reason, "network_outage");
    assert!(recovery.pending);

    let t0 = Instant::now();
    network_outage_tick(&restarted, t0).await;
    assert_eq!(probes.load(Ordering::SeqCst), 1);
    assert_eq!(
        execution_of(&restarted, &f.executions[0]).await.status,
        TaskExecutionStatus::Interrupted,
        "held while its provider is unreachable"
    );
    probe_with(&restarted, |_| ProbeOutcome::Reachable);
    network_outage_tick(&restarted, t0 + Duration::from_secs(61)).await;
    let execution = execution_of(&restarted, &f.executions[0]).await;
    if execution.status != TaskExecutionStatus::Working {
        // Says why the tick's resume was refused.
        let retry = crate::api::orchestration::resume_execution(
            axum::extract::State(restarted.clone()),
            axum::extract::Path(f.executions[0].clone()),
        )
        .await
        .0;
        panic!(
            "not resumed ({:?}); a direct resume answers {:?}",
            execution.status, retry.error
        );
    }
    assert_ne!(
        execution.dispatch_job_id.as_deref(),
        Some(f.jobs[0].id.as_str())
    );
}

/// A resume still refused once the hold reached its cap hands the execution to
/// a person with one notice and releases the hold.
#[tokio::test]
async fn a_resume_refused_past_the_cap_goes_to_a_person_and_releases_the_hold() {
    let f = fixture(&["ClaudeCode"]).await;
    stopped_for_outage(&f.state, &f.jobs[0]).await;
    let id = f.executions[0].clone();
    // The child room is gone: every resume is refused.
    f.state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "UPDATE task_executions SET sub_discussion_id = NULL WHERE id = ?1",
                [&id],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    probe_with(&f.state, |_| ProbeOutcome::Reachable);
    let t0 = Instant::now();

    network_outage_tick(&f.state, t0).await;
    assert_eq!(
        execution_of(&f.state, &f.executions[0]).await.status,
        TaskExecutionStatus::Interrupted,
        "tried again later"
    );
    network_outage_tick(&f.state, t0 + MAX_HOLD).await;
    network_outage_tick(&f.state, t0 + MAX_HOLD + Duration::from_secs(120)).await;

    assert_eq!(
        execution_of(&f.state, &f.executions[0]).await.status,
        TaskExecutionStatus::Escalated
    );
    let escalated = notices(&f.state, "orch-network-outage-escalated:").await;
    assert_eq!(escalated.len(), 1, "{escalated:?}");
    assert!(escalated[0].contains("intervention requise"));
    assert!(f.state.network_outage.held(&f.executions[0]).is_none());
    assert!(f.state.network_outage.held_agents().is_empty());
    let parked = f
        .state
        .db
        .with_read_conn(crate::db::orchestration::list_network_outage_parked)
        .await
        .unwrap();
    assert!(parked.is_empty());
}

/// A failed worker turn with no outage stop recorded is settled as before.
#[tokio::test]
async fn a_failure_without_an_outage_stop_is_not_parked_for_the_network() {
    let f = fixture(&["ClaudeCode"]).await;
    finish_dispatch_turn(
        &f.state,
        f.jobs[0].clone(),
        "API Error: Can't reach the API server (ENOTFOUND)".into(),
        false,
    )
    .await;
    assert_ne!(
        recovery_of(&f.state, &f.executions[0])
            .await
            .map(|recovery| recovery.recovery_reason)
            .as_deref(),
        Some("network_outage")
    );
}
