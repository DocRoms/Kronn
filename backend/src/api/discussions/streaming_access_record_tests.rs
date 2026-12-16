//! KT-2447 — an HTTP agent's room turn stores the access it really ran with:
//! the room's level and its source, not the restricted launch of the old switch.
use crate::models::{DiscussionMessage, MessageChannel, MessageRole, TrustLevel, TrustScope};
use axum::response::IntoResponse;
use serde_json::{json, Value};
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ROOM: &str = "http-access-room";

/// One LiteLLM turn in a project room at `level`, against a local upstream: the
/// access stored on its reply.
async fn recorded_access(level: TrustLevel) -> Value {
    let project = tempfile::tempdir().unwrap();
    let server = MockServer::start().await;
    let frame = json!({"choices":[{"index":0,"delta":{"content":"done"},"finish_reason":"stop"}]});
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(format!("data: {frame}\n\ndata: [DONE]\n\n")),
        )
        .mount(&server)
        .await;
    let mut config = crate::core::config::default_config();
    config.agents.lite_llm.base_url = Some(server.uri());
    config.agents.model_tiers.lite_llm.default = Some("proxy-model".into());
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let project_path = project.path().canonicalize().unwrap();
    let project_path = project_path.to_string_lossy().into_owned();
    db.with_conn(move |conn| {
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p-http', 'Project', ?1, datetime('now'), datetime('now'))",
            [&project_path],
        )?;
        conn.execute(
            "INSERT INTO discussions (id, project_id, title, agent, language, created_at, updated_at, awaiting_agent)
             VALUES (?1, 'p-http', 'Room', 'LiteLlm', 'en', datetime('now'), datetime('now'), 1)",
            [ROOM],
        )?;
        crate::db::trust::set_level(conn, TrustScope::Room, Some(ROOM), level, "t")?;
        let user = DiscussionMessage {
            id: "u1".into(),
            role: MessageRole::User,
            channel: MessageChannel::Main,
            content: "commit the change".into(),
            agent_type: None,
            timestamp: chrono::Utc::now(),
            tokens_used: 0,
            session_tokens_at_message: None,
            recovered_partial: false,
            auth_mode: None,
            model_tier: None,
            model: None,
            cost_usd: None,
            author_pseudo: None,
            author_avatar_email: None,
            author_cli_ordinal: None,
            session_continuity: None,
            kind: Default::default(),
            source_msg_id: None,
            duration_ms: None,
            lint_report: None,
            target_agent: None,
            reply_to_message_id: None,
        };
        crate::db::discussions::insert_message(conn, ROOM, &user)?;
        Ok(())
    })
    .await
    .unwrap();
    let state = crate::AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(config)),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    let (tx, rx) = tokio::sync::oneshot::channel();
    let response = super::make_agent_stream_inner(
        state.clone(),
        ROOM.into(),
        None,
        None,
        None,
        None,
        Some(tx),
    )
    .await
    .into_response();
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        axum::body::to_bytes(response.into_body(), usize::MAX),
    )
    .await
    .expect("bounded turn")
    .expect("SSE body");
    assert!(
        matches!(
            rx.await.unwrap(),
            super::AgentExecutionOutcome::Finished { success: true }
        ),
        "{}",
        String::from_utf8_lossy(&body)
    );
    let stored: Option<String> = state
        .db
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT access FROM messages WHERE discussion_id = ?1 AND role = 'Agent'",
                [ROOM],
                |row| row.get(0),
            )?)
        })
        .await
        .unwrap();
    serde_json::from_str(&stored.expect("the reply records its access")).unwrap()
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide: the discussion folder lands in a scratch home
async fn an_http_turn_records_the_room_level_it_ran_with() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let full = recorded_access(TrustLevel::Full).await;
    assert_eq!(full["level"], "full", "{full}");
    assert_eq!(full["origin"], format!("room:{ROOM}"), "{full}");
    assert_eq!(full["confinement"], "workspace_tools", "{full}");
    assert!(full["reasons"]
        .as_array()
        .is_some_and(|reasons| reasons.contains(&json!("level_full"))));

    let standard = recorded_access(TrustLevel::Standard).await;
    assert_eq!(standard["level"], "standard", "{standard}");
    assert_eq!(standard["origin"], format!("room:{ROOM}"), "{standard}");
    assert_eq!(standard["confinement"], "workspace_tools", "{standard}");
}
