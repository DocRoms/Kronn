//! KT-2103 — lowering the access stops the turn it tightens and says so; the old
//! per-agent switch reads and writes the level rows.
use crate::models::{AgentType, MessageRole, TrustLevel};
use std::sync::Arc;

const ROOM: &str = "d-lowered";

async fn state() -> crate::AppState {
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO discussions (id, title, agent, language, created_at, updated_at)
             VALUES (?1, 'Room', 'ClaudeCode', 'en', datetime('now'), datetime('now'))",
            [ROOM],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    crate::AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        )),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

#[tokio::test]
async fn a_lowered_level_stops_the_running_turn_and_the_room_says_so() {
    let state = state().await;
    let token = tokio_util::sync::CancellationToken::new();
    state
        .cancel_registry
        .lock()
        .unwrap()
        .insert(ROOM.into(), token.clone());
    let stopped = super::messaging::stop_turns_for_lowered_access(
        &state,
        &[ROOM.to_string(), "another-room".to_string()],
        TrustLevel::Standard,
    )
    .await;
    assert_eq!(stopped, vec![ROOM.to_string()]);
    assert!(token.is_cancelled());
    let lines: Vec<String> = state
        .db
        .with_read_conn(|conn| crate::db::discussions::list_messages(conn, ROOM))
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.role == MessageRole::System)
        .map(|message| message.content)
        .collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains("lowered to standard") && lines[0].contains("next turn"));
}

#[tokio::test]
async fn the_old_switch_writes_the_level_it_stands_for() {
    let state = state().await;
    crate::api::trust::apply_legacy_switch(
        &state,
        &AgentType::ClaudeCode,
        true,
        Some(crate::api::trust::SwitchGated::for_tests()),
    )
    .await
    .unwrap();
    let (level, source, _) = state
        .db
        .with_read_conn(|conn| {
            crate::core::access_launch::level_for(
                conn,
                &crate::db::trust::TrustOrigin::room(ROOM),
                &AgentType::ClaudeCode,
                false,
            )
        })
        .await
        .unwrap();
    // The row alone carries it (the stored switch is off here).
    assert_eq!((level, source.migrated), (TrustLevel::Full, true));
    crate::api::trust::apply_legacy_switch(&state, &AgentType::ClaudeCode, false, None)
        .await
        .unwrap();
    let after = state
        .db
        .with_read_conn(|conn| {
            crate::core::access_launch::level_for(
                conn,
                &crate::db::trust::TrustOrigin::room(ROOM),
                &AgentType::ClaudeCode,
                false,
            )
        })
        .await
        .unwrap();
    assert_eq!(after.0, TrustLevel::Standard);
}

async fn with_run(state: &crate::AppState, workflow: &str, run: &str, room: &str) {
    let (workflow, run, room) = (workflow.to_string(), run.to_string(), room.to_string());
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES (?1, 'w', '{}', '[]', datetime('now'), datetime('now'))",
                [&workflow],
            )?;
            conn.execute(
                "INSERT INTO workflow_runs (id, workflow_id, status, started_at)
                 VALUES (?1, ?2, 'Running', datetime('now'))",
                [&run, &workflow],
            )?;
            conn.execute(
                "INSERT INTO discussions (id, title, agent, language, created_at, updated_at, workflow_run_id)
                 VALUES (?1, 'Step room', 'ClaudeCode', 'en', datetime('now'), datetime('now'), ?2)",
                [&room, &run],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

async fn run_state(state: &crate::AppState, run: &str) -> (String, Vec<String>) {
    let (run, room) = (run.to_string(), format!("room-of-{run}"));
    state
        .db
        .with_read_conn(move |conn| {
            let status: String = conn.query_row(
                "SELECT status FROM workflow_runs WHERE id = ?1",
                [&run],
                |row| row.get(0),
            )?;
            let lines = crate::db::discussions::list_messages(conn, &room)?
                .into_iter()
                .filter(|message| message.role == MessageRole::System)
                .map(|message| message.content)
                .collect();
            Ok((status, lines))
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn lowering_a_workflow_stops_its_running_runs_and_says_why() {
    let state = state().await;
    with_run(&state, "wf-a", "run-a", "room-of-run-a").await;
    with_run(&state, "wf-b", "run-b", "room-of-run-b").await;
    let token = tokio_util::sync::CancellationToken::new();
    state
        .cancel_registry
        .lock()
        .unwrap()
        .insert("run-a".into(), token.clone());
    crate::api::trust::stop_runs_confined_by_lowering(
        &state,
        crate::models::TrustScope::Workflow,
        Some("wf-a"),
        TrustLevel::Standard,
    )
    .await;
    assert!(token.is_cancelled());
    let (status, lines) = run_state(&state, "run-a").await;
    assert_eq!(status, "Cancelled");
    assert!(
        lines.iter().any(|line| line.contains("Run it again")),
        "{lines:?}"
    );
    // Another workflow's run is untouched.
    assert_eq!(
        run_state(&state, "run-b").await,
        ("Running".to_string(), vec![])
    );
}

#[tokio::test]
async fn lowering_the_instance_spares_a_workflow_with_its_own_level() {
    let state = state().await;
    with_run(&state, "wf-a", "run-a", "room-of-run-a").await;
    with_run(&state, "wf-b", "run-b", "room-of-run-b").await;
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::set_level(
                conn,
                crate::models::TrustScope::Workflow,
                Some("wf-b"),
                TrustLevel::Full,
                "t",
            )
        })
        .await
        .unwrap();
    crate::api::trust::stop_runs_confined_by_lowering(
        &state,
        crate::models::TrustScope::Instance,
        None,
        TrustLevel::Standard,
    )
    .await;
    assert_eq!(run_state(&state, "run-a").await.0, "Cancelled");
    assert_eq!(run_state(&state, "run-b").await.0, "Running");
}

/// What can run at once in `ROOM`: its one running dispatch (the schema allows a
/// single one per room) and a stream launched without a dispatch (S3).
async fn two_running_replies(state: &crate::AppState) -> Vec<tokio_util::sync::CancellationToken> {
    state
        .db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order)
                 VALUES ('m-lowered', ?1, 'User', 'go', '2026-01-01T00:00:00Z', 1)",
                [ROOM],
            )?;
            conn.execute(
                "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id,
                     trigger_sort_order, dedupe_key, chain_prompt_ids_json, status,
                     available_at, created_at, updated_at)
                 VALUES ('job-a', ?1, 'm-lowered', 1, 'job-a', '[]', 'Running',
                     '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [ROOM],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    ["job-a", ROOM]
        .into_iter()
        .map(|id| {
            let token = tokio_util::sync::CancellationToken::new();
            state
                .cancel_registry
                .lock()
                .unwrap()
                .insert(id.into(), token.clone());
            token
        })
        .collect()
}

// S3 — lowering a room through its route stops everything running there: the
// dispatched reply and a stream launched without one.
#[tokio::test]
async fn lowering_a_room_through_the_route_stops_every_running_reply() {
    let state = state().await;
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::set_level(
                conn,
                crate::models::TrustScope::Room,
                Some(ROOM),
                TrustLevel::Full,
                "t",
            )
        })
        .await
        .unwrap();
    let tokens = two_running_replies(&state).await;
    let request: crate::models::SetTrustRequest =
        serde_json::from_value(serde_json::json!({ "level": "standard" })).unwrap();
    let reply = crate::api::trust::put_room(
        axum::extract::State(state.clone()),
        crate::api::trust::Confirm::on(crate::core::trust_proof::Channel::Ui),
        axum::extract::Path(ROOM.to_string()),
        axum::Json(request),
    )
    .await;
    assert!(reply.1 .0.success, "{:?}", reply.1 .0.error);
    assert!(tokens.iter().all(|token| token.is_cancelled()));
    let statuses: Vec<String> = state
        .db
        .with_read_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT status FROM agent_dispatch_jobs WHERE discussion_id = ?1 ORDER BY id",
            )?;
            let rows = statement
                .query_map([ROOM], |row| row.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
        .unwrap();
    assert_eq!(statuses, vec!["Cancelled"]);
}

async fn workflow_run(state: &crate::AppState, run: &str, steps: &str) {
    let (run, steps) = (run.to_string(), steps.to_string());
    state
        .db
        .with_conn(move |conn| {
            conn.execute(
                "INSERT INTO workflows (id, name, trigger_json, steps_json, created_at, updated_at)
                 VALUES (?1, 'w', '{}', ?2, datetime('now'), datetime('now'))",
                [&format!("wf-{run}"), &steps],
            )?;
            conn.execute(
                "INSERT INTO workflow_runs (id, workflow_id, status, started_at)
                 VALUES (?1, ?2, 'Running', datetime('now'))",
                [&run, &format!("wf-{run}")],
            )?;
            Ok(())
        })
        .await
        .unwrap();
}

// S4 — turning the old switch off stops the running runs whose workflow runs
// that agent, as any lowering does, and spares the others.
#[tokio::test]
async fn turning_the_switch_off_stops_the_runs_of_that_agent() {
    let state = state().await;
    crate::api::trust::apply_legacy_switch(
        &state,
        &AgentType::Codex,
        true,
        Some(crate::api::trust::SwitchGated::for_tests()),
    )
    .await
    .unwrap();
    workflow_run(&state, "run-codex", r#"[{"name":"s","agent":"Codex"}]"#).await;
    workflow_run(&state, "run-ollama", r#"[{"name":"s","agent":"Ollama"}]"#).await;
    crate::api::trust::apply_legacy_switch(&state, &AgentType::Codex, false, None)
        .await
        .unwrap();
    let status = |run: &'static str| {
        let state = state.clone();
        async move {
            state
                .db
                .with_read_conn(move |conn| {
                    Ok(conn.query_row(
                        "SELECT status FROM workflow_runs WHERE id = ?1",
                        [run],
                        |row| row.get::<_, String>(0),
                    )?)
                })
                .await
                .unwrap()
        }
    };
    assert_eq!(status("run-codex").await, "Cancelled");
    assert_eq!(status("run-ollama").await, "Running");
}

// S4 — when the running turns cannot be read, the switch turned off stops every
// running process instead of none.
#[tokio::test]
async fn a_switch_off_that_cannot_read_the_running_turns_stops_everything() {
    let state = state().await;
    let token = tokio_util::sync::CancellationToken::new();
    state
        .cancel_registry
        .lock()
        .unwrap()
        .insert("some-dispatch".into(), token.clone());
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch("DROP TABLE agent_dispatch_jobs")?;
            Ok(())
        })
        .await
        .unwrap();
    crate::api::trust::apply_legacy_switch(&state, &AgentType::ClaudeCode, false, None)
        .await
        .unwrap();
    assert!(token.is_cancelled());
}

// Item 16 — the schema allows one running dispatch per room: stopping "every"
// running dispatch and stopping "the first" are the same, so the route test above
// proves the lowering stop itself (it fails when the route stops nothing).
#[tokio::test]
async fn a_room_holds_one_running_dispatch_at_most() {
    let state = state().await;
    two_running_replies(&state).await;
    let second = state
        .db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO agent_dispatch_jobs (id, discussion_id, trigger_message_id,
                     trigger_sort_order, dedupe_key, chain_prompt_ids_json, status,
                     available_at, created_at, updated_at)
                 VALUES ('job-b', ?1, 'm-lowered', 1, 'job-b', '[]', 'Running',
                     '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                [ROOM],
            )?;
            Ok(())
        })
        .await;
    assert!(second.is_err(), "a second running dispatch was stored");
}

// N4 — running replies that cannot be read stop every running process.
#[tokio::test]
async fn a_turn_stop_that_cannot_read_the_running_replies_stops_everything() {
    let state = state().await;
    let token = tokio_util::sync::CancellationToken::new();
    state
        .cancel_registry
        .lock()
        .unwrap()
        .insert("another-room-dispatch".into(), token.clone());
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch("DROP TABLE agent_dispatch_jobs")?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(super::messaging::stop_running_turn(&state, ROOM).await);
    assert!(token.is_cancelled());
}

// NEW-2 — a run is matched on the agents its steps parse to: a step with no
// agent runs the default (Claude Code), a fallback names its agent at depth.
#[test]
fn a_workflow_names_the_agents_its_steps_run() {
    use crate::api::trust::steps_name_agent;
    let plain = r#"[{"name":"s","step_type":{"type":"Agent"}}]"#;
    assert!(steps_name_agent(plain, &AgentType::ClaudeCode));
    assert!(!steps_name_agent(plain, &AgentType::Codex));
    let chained = r#"[{"name":"s","step_type":{"type":"Agent"},"agent":"Codex",
        "agent_fallback":[{"agent":"OpenCode"}]}]"#;
    assert!(steps_name_agent(chained, &AgentType::OpenCode));
    assert!(steps_name_agent(chained, &AgentType::Codex));
    assert!(!steps_name_agent(chained, &AgentType::GeminiCli));
    assert!(!steps_name_agent(chained, &AgentType::ClaudeCode));
    // A prompt that mentions an agent names none.
    let prompt = r#"[{"name":"s","step_type":{"type":"Agent"},"agent":"Codex",
        "prompt_template":"ask \"OpenCode\" later"}]"#;
    assert!(!steps_name_agent(prompt, &AgentType::OpenCode));
    assert!(steps_name_agent("not json", &AgentType::OpenCode));
}

// N1 — a debate participant runs at the level its room turn would: a human's
// Standard holds whatever the old switch says, and a native agent's switch is
// its enable, never Accès complet.
#[tokio::test]
async fn a_debate_turn_follows_the_room_level_not_the_switch() {
    let state = state().await;
    let full = |agent: AgentType, has_project: bool, overlaps: bool, switch: bool| {
        let state = state.clone();
        async move {
            state
                .db
                .with_read_conn(move |conn| {
                    super::orchestration::debate_full_access(
                        conn,
                        ROOM,
                        &agent,
                        has_project,
                        overlaps,
                        switch,
                    )
                })
                .await
                .unwrap()
        }
    };
    let host = crate::core::access_launch::host_facts();
    // No human level: the switch still lifts Claude Code, until the access UI ships.
    assert!(full(AgentType::ClaudeCode, true, false, true).await);
    assert!(full(AgentType::ClaudeCode, false, false, true).await);
    assert!(!full(AgentType::ClaudeCode, true, false, false).await);
    assert!(!full(AgentType::ClaudeCode, true, true, true).await);
    assert!(!full(AgentType::OpenCode, true, false, true).await);
    assert!(!full(AgentType::OpenCode, false, false, true).await);
    assert!(full(AgentType::Ollama, true, false, true).await);
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::set_level(
                conn,
                crate::models::TrustScope::Room,
                Some(ROOM),
                TrustLevel::Standard,
                "t",
            )
        })
        .await
        .unwrap();
    for has_project in [true, false] {
        assert!(!full(AgentType::ClaudeCode, has_project, false, true).await);
    }
    // Codex in a container has no sandbox to hold it at any level.
    assert_eq!(
        full(AgentType::Codex, true, false, true).await,
        host.in_container
    );
}

// F7 — a stop of the room's turn reaches a debate running in it.
#[tokio::test]
async fn a_room_stop_reaches_its_running_debate() {
    let state = state().await;
    // A native peer's run holds the bare key; the debate never takes it over.
    let peer = crate::CancelGuard::try_insert(&state.cancel_registry, ROOM).unwrap();
    let debate = super::orchestration::debate_cancel_guard(&state, ROOM);
    drop(super::orchestration::debate_cancel_guard(
        &state,
        "other-room",
    ));
    assert!(state.cancel_registry.lock().unwrap().contains_key(ROOM));
    assert!(super::messaging::stop_running_turn(&state, ROOM).await);
    assert!(debate.token.is_cancelled());
    assert!(peer.token.is_cancelled());
}

// F7 / Argon N1 — a debate turn reads its level at each spawn, and a confined
// Claude Code or Codex turn carries the room decision with the registered
// projects to hide.
#[tokio::test]
async fn a_debate_turn_is_confined_like_a_room_turn_and_reads_its_level_each_time() {
    let state = state().await;
    let access = |agent: AgentType, switch: bool| {
        let state = state.clone();
        async move {
            state
                .db
                .with_read_conn(move |conn| {
                    super::orchestration::debate_access(conn, ROOM, &agent, true, false, switch)
                })
                .await
                .unwrap()
        }
    };
    let host = crate::core::access_launch::host_facts();
    let (full, confined) = access(AgentType::ClaudeCode, true).await;
    assert!(full);
    assert!(confined.is_none());
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::set_level(
                conn,
                crate::models::TrustScope::Room,
                Some(ROOM),
                TrustLevel::Standard,
                "t",
            )
        })
        .await
        .unwrap();
    let (full, confined) = access(AgentType::ClaudeCode, true).await;
    assert!(!full);
    let confined = confined.expect("a confined debate turn carries its access");
    if confined.confinement == crate::core::access::Confinement::ClaudeSandbox {
        assert!(confined.registered_unread.is_none());
    }
    // F4 — a project list that could not be read refuses the confined launch.
    let launch = crate::agents::runner::registered_for_launch;
    assert_eq!(launch(Some(&confined)).unwrap(), confined.registered);
    let mut unread = confined.clone();
    unread.registered_unread = Some("database is locked".into());
    assert!(launch(Some(&unread))
        .unwrap_err()
        .contains("database is locked"));
    if !host.in_container {
        let (_, codex) = access(AgentType::Codex, false).await;
        assert!(codex.is_some());
    }
}

// KT-2451 (NEON 3) — a native agent's debate turn carries its decision with or
// without a project, read with its saved enable: off, it is refused at every
// level, Accès complet included; on, below Full it is refused, never brokered.
#[test]
fn a_native_debate_turn_reads_its_enable_and_level_with_or_without_a_project() {
    use crate::core::access::Reason;
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    let access = |agent: &AgentType, has_project: bool| {
        super::orchestration::debate_access(&conn, ROOM, agent, has_project, false, true).unwrap()
    };
    let room = crate::models::TrustScope::Room;
    for agent in [
        AgentType::OpenCode,
        AgentType::GeminiCli,
        AgentType::CopilotCli,
        AgentType::Kiro,
        AgentType::Vibe,
    ] {
        crate::db::trust::set_level(&conn, room, Some(ROOM), TrustLevel::Full, "t").unwrap();
        for has_project in [true, false] {
            let on = crate::core::config::test_native_enabled::set(&agent, true);
            let (full, decided) = access(&agent, has_project);
            let decided = decided.expect("a native debate turn carries its access");
            assert!(full, "{agent:?} {has_project}");
            assert_eq!(decided.launchable, Ok(()), "{agent:?} {has_project}");
            drop(on);
            let _off = crate::core::config::test_native_enabled::set(&agent, false);
            let (full, decided) = access(&agent, has_project);
            assert!(!full, "{agent:?} {has_project}: launched while not enabled");
            assert_eq!(
                decided
                    .expect("a native debate turn carries its access")
                    .launchable,
                Err(Reason::NativeNotEnabled),
                "{agent:?} {has_project}"
            );
        }
        crate::db::trust::set_level(&conn, room, Some(ROOM), TrustLevel::Standard, "t").unwrap();
        let _on = crate::core::config::test_native_enabled::set(&agent, true);
        for has_project in [true, false] {
            let (full, decided) = access(&agent, has_project);
            assert!(!full, "{agent:?} {has_project}");
            assert_eq!(
                decided
                    .expect("a native debate turn carries its access")
                    .launchable,
                Err(Reason::NativeFullLevelRequired),
                "{agent:?} {has_project}"
            );
        }
    }
}
