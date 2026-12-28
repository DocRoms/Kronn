//! KT-1244 — what an HTTP step posts in its room, through the discussions.
use super::*;

#[path = "agent_room_fixture.rs"]
mod fixture;
use fixture::{activation, call, executor, messages, names, question, state};

/// DoD 1 + 2 — LiteLLM and a custom provider (OpenRouter) are accepted; the
/// step posts its analysis and a question, the room's own API reads them back,
/// and the step's agent is their author.
#[tokio::test]
async fn an_http_step_posts_and_asks_in_its_room_as_its_agent() {
    for agent in [AgentType::LiteLlm, AgentType::Custom] {
        let state = state().await;
        let active = activation(&state, agent.clone()).await;
        let tools = executor(&state, &active);
        let offered = names(tools.as_ref());
        for tool in ["disc_read", "disc_append", "disc_question_list"] {
            assert!(offered.iter().any(|name| name == tool), "{agent:?}: {tool}");
        }

        let posted = call(
            tools.as_ref(),
            "disc_append",
            json!({"content": question("scope")}),
        )
        .await;
        assert!(posted.ok, "{}", posted.content);
        assert_eq!(posted.content["appended"], 1);
        assert!(
            posted.content.get("invalid_cards").is_none(),
            "{}",
            posted.content
        );

        // What the room's API says, not what the agent was told.
        let (status, axum::Json(listed)) = crate::api::discussion_questions::list(
            axum::extract::State(state.clone()),
            axum::extract::Path("room-a".into()),
        )
        .await;
        assert_eq!(status, axum::http::StatusCode::OK);
        let listed = listed.data.unwrap();
        assert_eq!(listed.pending_count, 1);
        assert_eq!(listed.questions[0].key, "scope");

        let read_back = call(
            tools.as_ref(),
            "disc_question_list",
            json!({"key": "scope"}),
        )
        .await;
        assert!(read_back.ok, "{}", read_back.content);
        assert_eq!(read_back.content["matching_count"], 1);
        assert_eq!(read_back.content["questions"][0]["state"], "pending");
        assert_eq!(
            read_back.content["questions"][0]["link"],
            "/discussions/room-a?question=scope"
        );
        let pending = call(tools.as_ref(), "disc_question_list", json!({})).await;
        assert_eq!(pending.content["questions"][0]["key"], "scope");
        let absent = call(tools.as_ref(), "disc_question_list", json!({"key": "nope"})).await;
        assert_eq!(absent.content["matching_count"], 0);

        let thread = call(tools.as_ref(), "disc_read", json!({"limit": 5})).await;
        assert!(thread.ok, "{}", thread.content);
        assert_eq!(thread.content["total_messages"], 1);
        assert_eq!(thread.content["messages"][0]["role"], "Agent");
        assert_eq!(
            thread.content["messages"][0]["agent_type"],
            format!("{agent:?}")
        );

        let stored = messages(&state, "room-a").await;
        assert_eq!(stored.len(), 1);
        assert_eq!(stored[0].agent_type, Some(agent.clone()));
        let (identity, running) = state
            .db
            .with_read_conn({
                let id = stored[0].id.clone();
                move |conn| crate::db::workflow_step_rooms::message_author(conn, "room-a", &id)
            })
            .await
            .unwrap()
            .expect("the message is the step's");
        assert_eq!(identity.step_name, "analyse");
        assert!(running);
        // KT-883 — the room shows the step working.
        let working = state
            .db
            .with_read_conn(|conn| {
                crate::db::workflow_step_rooms::list_active_for_discussion(conn, "room-a")
            })
            .await
            .unwrap();
        assert_eq!(working.len(), 1);
        assert_eq!(working[0].agent_type, agent);
        active.finish().await;
    }
}

/// DoD 5 — the tools stop with the step, and with a backend restart.
#[tokio::test]
async fn the_room_tools_stop_with_the_step_and_at_boot() {
    let state = state().await;
    let active = activation(&state, AgentType::LiteLlm).await;
    let tools = executor(&state, &active);
    assert!(
        call(tools.as_ref(), "disc_append", json!({"content": "one"}))
            .await
            .ok
    );

    // A restart revokes the membership while nothing else knows the step died.
    state
        .db
        .with_conn(crate::db::workflow_step_rooms::revoke_all_after_restart)
        .await
        .unwrap();
    for (tool, arguments) in [
        ("disc_append", json!({"content": "two"})),
        ("disc_read", json!({})),
        ("disc_question_list", json!({})),
    ] {
        let outcome = call(tools.as_ref(), tool, arguments).await;
        assert!(!outcome.ok, "{tool}: {}", outcome.content);
        assert!(outcome.content["error"]
            .as_str()
            .unwrap()
            .contains("membership has ended"));
    }
    assert_eq!(messages(&state, "room-a").await.len(), 1);

    // The end of the step ends the membership, and the tools with it.
    let state = self::state().await;
    let active = activation(&state, AgentType::LiteLlm).await;
    let tools = executor(&state, &active);
    let session = active.member().unwrap().session_id.clone();
    let status = |state: &AppState, session: String| {
        let db = state.db.clone();
        async move {
            db.with_read_conn(move |conn| {
                Ok(conn.query_row(
                    "SELECT status FROM discussion_sessions WHERE session_id = ?1",
                    [session],
                    |row| row.get::<_, String>(0),
                )?)
            })
            .await
            .unwrap()
        }
    };
    assert_eq!(status(&state, session.clone()).await, "active");
    active.finish().await;
    assert_eq!(status(&state, session).await, "left");
    let after = call(tools.as_ref(), "disc_append", json!({"content": "late"})).await;
    assert!(!after.ok, "{}", after.content);
    assert!(messages(&state, "room-a").await.is_empty());

    // A step dropped without a verdict (cancellation) ends it as well.
    let active = activation(&state, AgentType::Ollama).await;
    let tools = executor(&state, &active);
    drop(active);
    let mut refused = false;
    for _ in 0..100 {
        let outcome = call(tools.as_ref(), "disc_read", json!({})).await;
        if !outcome.ok {
            refused = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(refused, "a dropped step keeps no tools");
}

/// KT-2085 — while a card waits, its key is refused back to the poster with the
/// reason; once answered, the same key opens a new round, which the read by key
/// returns with the answered round as history.
#[tokio::test]
async fn a_key_asked_again_reads_back_as_its_latest_round() {
    let state = state().await;
    let active = activation(&state, AgentType::LiteLlm).await;
    let tools = executor(&state, &active);
    let ask = || {
        call(
            tools.as_ref(),
            "disc_append",
            json!({"content": question("scope")}),
        )
    };
    assert!(ask().await.ok);

    let refused = ask().await;
    assert!(
        refused.ok,
        "the message itself is posted: {}",
        refused.content
    );
    assert_eq!(refused.content["invalid_cards"][0]["key"], "scope");
    assert!(
        refused.content["invalid_cards"][0]["reason"]
            .as_str()
            .unwrap_or_default()
            .contains("still waiting for an answer"),
        "{}",
        refused.content
    );

    let first = state
        .db
        .with_conn(|conn| {
            let id = crate::db::discussion_questions::list(conn, "room-a")?.questions[0]
                .id
                .clone();
            let request = crate::db::discussion_questions::AnswerDiscussionQuestionRequest {
                revision: None,
                selected_option_ids: vec!["a".into()],
                item_answers: vec![],
                text: None,
                idempotency_key: "answer-1".into(),
            };
            Ok(crate::db::discussion_questions::answer(
                conn, "room-a", &id, &request, "Romu", None,
            )?)
        })
        .await
        .unwrap();

    let asked_again = ask().await;
    assert!(asked_again.ok, "{}", asked_again.content);
    assert!(
        asked_again.content.get("invalid_cards").is_none(),
        "{}",
        asked_again.content
    );
    let read_back = call(
        tools.as_ref(),
        "disc_question_list",
        json!({"key": "scope"}),
    )
    .await;
    assert!(read_back.ok, "{}", read_back.content);
    assert_eq!(read_back.content["matching_count"], 1);
    assert_eq!(read_back.content["questions"][0]["state"], "pending");
    assert_ne!(read_back.content["questions"][0]["id"], first.id.as_str());
    assert_eq!(
        read_back.content["previous_rounds"][0]["id"],
        first.id.as_str()
    );
    assert_eq!(read_back.content["previous_rounds"][0]["state"], "answered");
    active.finish().await;
}
