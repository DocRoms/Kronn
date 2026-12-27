use super::*;
use crate::db::agent_dispatch::{self, claim, mark_agent_started, mark_completed, mark_failed};

async fn state() -> AppState {
    let db = std::sync::Arc::new(crate::db::Database::open_in_memory().unwrap());
    db.with_conn(|conn| {
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p', 'Project', '/nowhere', datetime('now'), datetime('now'))",
            [],
        )?;
        for id in ["room", "other"] {
            conn.execute(
                "INSERT INTO discussions (id, project_id, title, agent, language, created_at, updated_at)
                 VALUES (?1, 'p', 'Room', 'ClaudeCode', 'fr', datetime('now'), datetime('now'))",
                [id],
            )?;
        }
        conn.execute(
            "INSERT INTO external_api_connections
                 (id, display_name, mention_alias, credential_slug, origin_preset, endpoint)
             VALUES ('c', 'C', 'c', 'c', 'other', 'http://127.0.0.1:9')",
            [],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    AppState::new_defaults(
        std::sync::Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        )),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

async fn call(
    state: &AppState,
    room: &str,
    body: serde_json::Value,
) -> Result<AgentRunReply, Refusal> {
    let mut body = body;
    body["wait_secs"] = json!(0);
    let body = serde_json::from_value(body).unwrap();
    request(state, room, Some(AgentType::Codex), None, body).await
}

fn ask(target: &str, prompt: &str) -> serde_json::Value {
    json!({"target": target, "prompt": prompt})
}

/// Take the waiting job of a run and end it, as the dispatcher does.
async fn end(state: &AppState, run: &str, answer: Result<&str, &str>) {
    let (run, answer) = (
        run.to_string(),
        answer.map(str::to_string).map_err(str::to_string),
    );
    state
        .db
        .with_conn(move |conn| {
            let job: String = conn.query_row(
                "SELECT id FROM agent_dispatch_jobs WHERE discussion_id = ?1 AND status = 'Pending'",
                [&run],
                |row| row.get(0),
            )?;
            claim(conn, &job)?.expect("claimed");
            mark_agent_started(conn, &job)?;
            match answer {
                Ok(text) => {
                    let mut message = question(&text, Some(AgentType::Ollama), &AgentType::Ollama);
                    message.target_agent = None;
                    message.model = Some("served".into());
                    message.tokens_used = 12;
                    crate::db::discussions::insert_message(conn, &run, &message)?;
                    conn.execute(
                        "UPDATE messages SET agent_dispatch_job_id = ?2, agent_run_succeeded = 1
                         WHERE id = ?1",
                        [&message.id, &job],
                    )?;
                    mark_completed(conn, &job)?;
                }
                Err(error) => {
                    mark_failed(conn, &job, &error)?;
                }
            }
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn only_the_proven_launcher_owns_the_agent_job_even_after_a_retry() {
    let state = state().await;
    let (a, b) = state
        .db
        .with_conn(|conn| {
            let join = |name| {
                crate::db::discussion_sessions::join_disc_session_resumable(
                    conn, "room", "Codex", name,
                )
            };
            Ok((join("a")?, join("b")?))
        })
        .await
        .unwrap();
    let mut body = ask("http:c", "Check");
    body["session_credential"] = json!(a.resume_token);
    body["idempotency_key"] = json!("once");
    let first = call(&state, "room", body.clone()).await.unwrap();
    body["session_credential"] = json!(b.resume_token);
    let retry = call(&state, "room", body).await.unwrap();
    assert_eq!(first.view.run_id, retry.view.run_id);
    let owner = state
        .db
        .with_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT launch_cli_session_id FROM agent_dispatch_jobs WHERE discussion_id = ?1",
                [first.view.run_id],
                |r| r.get::<_, i64>(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(owner, a.session_pk);
}

#[tokio::test]
async fn one_call_asks_and_the_same_tool_follows_and_continues() {
    let state = state().await;
    let started = call(&state, "room", ask("http:c", "Is it fine?\nDetails"))
        .await
        .unwrap();
    assert_eq!(started.view.state, AgentRunState::Queued);
    assert_eq!(started.asked.as_ref().unwrap().target, "http:c");
    assert_eq!(started.asked.as_ref().unwrap().cost, ModelCostHint::Unknown);
    let next = started.view.next_call.clone().unwrap();
    assert_eq!(next.tool, "agent_run");
    let run = started.view.run_id.clone();
    assert_eq!(next.arguments["run_id"], run);

    let opened = run.clone();
    let (disc, job) = state
        .db
        .with_conn(move |conn| {
            Ok((
                crate::db::discussions::get_discussion(conn, &opened)?,
                agent_dispatch::find_active_for_discussion(conn, &opened)?,
            ))
        })
        .await
        .unwrap();
    let (disc, job) = (disc.unwrap(), job.unwrap());
    assert_eq!(disc.title, "Is it fine?");
    assert_eq!(disc.project_id.as_deref(), Some("p"));
    assert_eq!(disc.language, "fr");
    assert_eq!(disc.connection_id.as_deref(), Some("c"));
    assert_eq!(job.connection_id.as_deref(), Some("c"));

    let busy = call(&state, "room", json!({"run_id": run, "prompt": "And?"}))
        .await
        .unwrap_err();
    assert_eq!(busy.0, ApiErrorCode::Conflict);

    end(&state, &run, Ok("Yes.")).await;
    let done = call(&state, "room", json!({"run_id": run})).await.unwrap();
    assert_eq!(done.view.state, AgentRunState::Succeeded);
    assert_eq!(done.view.next_call, None);
    assert_eq!(done.asked.as_ref().unwrap().answer.as_deref(), Some("Yes."));
    assert_eq!(
        done.asked.as_ref().unwrap().model.as_deref(),
        Some("served")
    );
    assert_eq!(done.asked.as_ref().unwrap().tokens, Some(12));

    let again = call(&state, "room", json!({"run_id": run, "prompt": "Why?"}))
        .await
        .unwrap();
    assert_eq!(again.view.run_id, run);
    assert_eq!(again.view.state, AgentRunState::Queued);
    assert_eq!(
        again.asked.as_ref().unwrap().answer,
        None,
        "an earlier answer is not this one"
    );
    end(&state, &run, Err("connection refused")).await;
    let failed = call(&state, "room", json!({"run_id": run})).await.unwrap();
    assert_eq!(failed.view.outcome, Some(AgentRunOutcome::Failed));
    assert!(failed.view.reason.contains("connection refused"));
}

#[tokio::test]
async fn a_repeated_call_starts_nothing_twice() {
    let state = state().await;
    let mut body = ask("agent:ollama", "Once");
    body["idempotency_key"] = json!("k");
    let first_body = body.clone();
    let first = call(&state, "room", body.clone()).await.unwrap();
    let second = call(&state, "room", body.clone()).await.unwrap();
    assert_eq!(first.view.run_id, second.view.run_id);
    // Another discussion has keys of its own.
    let elsewhere = call(&state, "other", body.clone()).await.unwrap();
    assert_ne!(first.view.run_id, elsewhere.view.run_id);
    body["prompt"] = json!("Something else");
    let refused = call(&state, "room", body).await.unwrap_err();
    assert_eq!(refused.0, ApiErrorCode::Conflict);

    let mut other = ask("agent:codex", "Once");
    other["idempotency_key"] = json!("k");
    let refused = call(&state, "room", other).await.unwrap_err();
    assert_eq!(refused.0, ApiErrorCode::Conflict, "another agent");

    let run = first.view.run_id;
    end(&state, &run, Ok("One")).await;
    let more = json!({"run_id": run, "prompt": "Two?", "idempotency_key": "k2"});
    call(&state, "room", more.clone()).await.unwrap();
    end(&state, &run, Ok("Two")).await;
    // Each repeat gives the answer of its own turn.
    for (body, answer) in [(first_body, "One"), (more, "Two")] {
        let reply = call(&state, "room", body).await.unwrap();
        assert_eq!(reply.asked.unwrap().answer.as_deref(), Some(answer));
    }
    let jobs: i64 = state
        .db
        .with_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT COUNT(*) FROM agent_dispatch_jobs WHERE discussion_id = ?1",
                [run],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(jobs, 2);
}

#[tokio::test]
async fn a_run_stays_with_its_discussion_and_starts_no_other() {
    let state = state().await;
    let run = call(&state, "room", ask("agent:codex", "Look"))
        .await
        .unwrap()
        .view
        .run_id;
    for body in [
        json!({"run_id": run}),
        json!({"run_id": run, "prompt": "Mine?"}),
        json!({"run_id": "room"}),
    ] {
        let refused = call(&state, "other", body).await.unwrap_err();
        assert_eq!(refused.0, ApiErrorCode::NotFound);
    }
    let nested = call(&state, &run, ask("agent:ollama", "Help"))
        .await
        .unwrap_err();
    assert!(nested.1.contains("cannot start another"), "{}", nested.1);

    // A message someone else wrote there is not an answer to this discussion.
    end(&state, &run, Ok("Seen")).await;
    let there = run.clone();
    let discussion = state
        .db
        .with_conn(move |conn| crate::db::discussions::get_discussion(conn, &there))
        .await
        .unwrap()
        .unwrap();
    state
        .db
        .with_conn(move |conn| {
            post(
                conn,
                &discussion,
                "From the page",
                QuestionAuthor {
                    agent: None,
                    credential: None,
                },
                &discussion.id,
                "peer:x",
            )
        })
        .await
        .unwrap();
    let reply = call(&state, "room", json!({"run_id": run})).await.unwrap();
    assert_eq!(reply.asked.unwrap().answer.as_deref(), Some("Seen"));
}

#[tokio::test]
async fn what_cannot_be_asked_says_why() {
    let state = state().await;
    for (body, word) in [
        (json!({}), "run_id"),
        (json!({"prompt": "Hi"}), "target"),
        (ask("http:gone", "Hi"), "no connection"),
        (ask("comfyui", "Hi"), "cannot answer"),
        (ask("Codex", "Hi"), "model_list"),
        (
            json!({"run_id": "x", "prompt": "Hi", "model": "m"}),
            "keeps its agent",
        ),
        (
            ask("agent:ollama", &"x".repeat(MAX_PROMPT_BYTES + 1)),
            "bytes",
        ),
    ] {
        let refused = call(&state, "room", body.clone()).await.unwrap_err();
        assert!(refused.1.contains(word), "{body}: {}", refused.1);
    }
    for n in 0..MAX_ACTIVE {
        call(&state, "room", ask("agent:ollama", &format!("q{n}")))
            .await
            .unwrap();
    }
    let full = call(&state, "room", ask("agent:ollama", "one more"))
        .await
        .unwrap_err();
    assert_eq!(full.0, ApiErrorCode::Conflict);
}

#[tokio::test]
async fn an_asked_agent_is_held_to_the_level_of_the_one_that_asks() {
    let state = state().await;
    let opener = TrustOrigin {
        discussion_ids: vec!["room".into()],
        workflow_run_id: None,
        workflow_id: None,
        project_id: Some("p".into()),
    };
    let mut body = ask("agent:claude-code", "Look");
    body["wait_secs"] = json!(0);
    let body = serde_json::from_value(body).unwrap();
    let run = request(&state, "room", None, Some(opener), body)
        .await
        .unwrap()
        .view
        .run_id;
    let lender: String = state
        .db
        .with_conn(move |conn| {
            Ok(conn.query_row(
                "SELECT lender_id FROM trust_lenders WHERE opened_kind = 'room' AND opened_id = ?1",
                [run],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    assert_eq!(lender, "room");
}

fn code(body: serde_json::Value) -> AgentRunRequest {
    let mut body = body;
    body["mode"] = json!("code");
    serde_json::from_value(body).unwrap()
}

#[tokio::test]
async fn code_names_the_worker_each_provider_takes() {
    let state = state().await;
    for target in ["agent:codex", "agent:ollama", "http:c"] {
        let request = code(json!({"target": target, "task_reference": "KT-1"}));
        let sent = launch_arguments(&state, &request).await.unwrap();
        let worker: MessageTarget = serde_json::from_value(sent["worker"].clone()).unwrap();
        crate::db::orchestration::ensure_task_worker_transport_compatible(&worker).unwrap();
        assert_eq!(worker.connection_id.is_some(), target == "http:c");
    }
    for (body, says) in [
        (json!({"target": "agent:codex"}), "task_reference"),
        (json!({"task_reference": "KT-1"}), "target"),
        (
            json!({"target": "agent:codex", "task_reference": "KT-1", "prompt": "x"}),
            "the task is the brief",
        ),
    ] {
        let refusal = launch_arguments(&state, &code(body)).await.unwrap_err();
        assert!(refusal.1.contains(says), "{}", refusal.1);
    }
}

#[tokio::test]
async fn an_execution_is_read_from_its_discussion_and_advises_its_lead() {
    let state = state().await;
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "PRAGMA foreign_keys = OFF;
                 INSERT INTO orchestration_runs
                     (id, discussion_id, created_at, updated_at)
                 VALUES ('o', 'room', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO planning_tasks (id, task_number, title, created_at, updated_at)
                 VALUES ('t', 1, 'T', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
                 INSERT INTO task_executions
                     (id, orchestration_run_id, task_id, parent_discussion_id, status,
                      lead_agent_type, lead_generation, lead_lease_until, created_at, updated_at)
                 VALUES ('run', 'o', 't', 'room', 'Working',
                      'Codex', 1, unixepoch() + 60, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let read = |room: &'static str, reader| {
        let state = state.clone();
        async move { wait_and_load(&state, room, "run", reader, None, Some(0)).await }
    };
    let lead = read("room", Reader::Native(AgentType::Codex))
        .await
        .unwrap();
    assert!(lead.view.next_call.is_some());
    for other in [
        Reader::Native(AgentType::Ollama),
        Reader::Cli("gone".into()),
        Reader::Unknown,
    ] {
        let reply = read("room", other).await.unwrap();
        assert_eq!(reply.view.state, lead.view.state);
        assert!(reply.view.next_call.is_none());
    }
    let elsewhere = read("other", Reader::Native(AgentType::Codex)).await;
    assert!(elsewhere.is_err());
}
