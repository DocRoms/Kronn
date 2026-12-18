//! KT-2451 — every reader of a room's code access says what an HTTP model of
//! the room does as its turn runs: the scope, the grant receipts and replies.
use super::*;
use crate::core::config::default_config;
use crate::db::Database;
use crate::models::discussion_scope::CodeEdit;
use crate::models::{AgentType, AppConfig};
use crate::DEFAULT_MAX_CONCURRENT_AGENTS;
use std::sync::Arc;
use tokio::sync::RwLock;

/// A project room whose agent is Claude Code and whose participant is Ollama,
/// at `tier`, with `edit` applied to the settings.
async fn room(tier: &'static str, edit: impl FnOnce(&mut AppConfig)) -> AppState {
    let db = Arc::new(Database::open_in_memory().unwrap());
    db.with_conn(move |conn| {
        let now = chrono::Utc::now().to_rfc3339();
        for id in ["app", "infra"] {
            conn.execute(
                "INSERT INTO projects(id, name, path, created_at, updated_at) VALUES (?1, ?1, '/tmp/' || ?1, ?2, ?2)",
                rusqlite::params![id, now],
            )?;
        }
        conn.execute(
            "INSERT INTO discussions(id, title, project_id, agent, participants_json, model_tier, created_at, updated_at) \
             VALUES ('room', 'room', 'app', 'ClaudeCode', '[\"Ollama\"]', ?2, ?1, ?1)",
            rusqlite::params![now, tier],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    let mut config = default_config();
    edit(&mut config);
    AppState::new_defaults(
        Arc::new(RwLock::new(config)),
        db,
        DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

fn tools_off(config: &mut AppConfig) {
    config.agents.ollama.tools_enabled = Some(false);
}

fn ollama_edit(scope: &DiscussionScope) -> CodeEdit {
    scope
        .code_access
        .iter()
        .find(|each| each.agent == AgentType::Ollama)
        .expect("Ollama is an agent of the room")
        .edit
}

async fn scope(state: &AppState) -> DiscussionScope {
    let (status, Json(reply)) = get_scope(State(state.clone()), Path("room".into()), None).await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    reply.data.unwrap()
}

/// The receipts of the room's code grants.
async fn code_receipts(state: &AppState) -> Vec<String> {
    state
        .db
        .with_read_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT content FROM messages WHERE discussion_id = 'room' \
                 AND id LIKE 'scope-grant:%' AND content LIKE '%granted code%'",
            )?;
            let rows = statement
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok(rows)
        })
        .await
        .unwrap()
}

#[tokio::test]
async fn a_code_grant_never_says_a_tool_less_http_model_edits_it() {
    let state = room("default", tools_off).await;
    assert_eq!(ollama_edit(&scope(&state).await), CodeEdit::NoFileTools);
    let request = GrantDiscussionProjectRequest {
        project_id: Some("infra".into()),
        all: false,
        general: false,
        access: ScopeAccess::Code,
        confirm: None,
        expected_fingerprint: None,
    };
    let (status, Json(reply)) = grant_checked(
        state.clone(),
        "room".into(),
        request,
        Some("infra".into()),
        ScopeGrantSource::Link,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let grant = reply.data.unwrap();
    let (status, Json(reply)) = revoke(
        State(state.clone()),
        Path(("room".to_owned(), grant.id)),
        Json(RevokeDiscussionProjectRequest { reason: None }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(ollama_edit(&reply.data.unwrap()), CodeEdit::NoFileTools);
    // A request a human approves.
    let filed = state
        .db
        .with_conn(|conn| {
            discussion_scope::file_request(
                conn,
                "room",
                Some("infra"),
                "infra",
                ScopeAccess::Code,
                "edit it",
                "@ClaudeCode",
            )
        })
        .await
        .unwrap();
    let Filed::New(request) = filed else {
        panic!("a new request: {filed:?}");
    };
    let (status, Json(reply)) = decide(
        state.clone(),
        "room".into(),
        request.id,
        Some(ScopeAccess::Code),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    assert_eq!(ollama_edit(&reply.data.unwrap()), CodeEdit::NoFileTools);
    let receipts = code_receipts(&state).await;
    assert_eq!(receipts.len(), 2, "{receipts:?}");
    for receipt in receipts {
        assert!(
            receipt.contains("Ollama no, its model uses no file tools"),
            "{receipt}"
        );
    }
}

#[tokio::test]
async fn a_request_the_level_grants_tells_a_tool_less_asker_it_cannot_edit() {
    let state = room("default", tools_off).await;
    state
        .db
        .with_conn(|conn| {
            crate::db::trust::set_level(
                conn,
                crate::models::TrustScope::Room,
                Some("room"),
                crate::models::TrustLevel::Full,
                "Romu",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let caller = crate::core::bridge_token::BridgeCaller {
        token_id: "token".into(),
        project: Some("app".into()),
        own_discussions: vec!["room".into()],
        own_run: None,
        agent: Some(crate::core::api_access::AgentIdentity {
            agent_type: AgentType::Ollama,
            model: None,
        }),
        room_agent_of: vec!["room".into()],
        own_execution: None,
        own_sessions: Vec::new(),
        full_access: true,
    };
    let (status, Json(reply)) = file_request(
        State(state.clone()),
        Some(axum::Extension(caller)),
        Path("room".into()),
        Json(FileScopeRequest {
            project: "infra".into(),
            access: ScopeAccess::Code,
            reason: "edit it".into(),
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{:?}", reply.error);
    let reply = reply.data.unwrap();
    assert_eq!(reply.status, "granted_by_trust");
    assert!(
        reply.next.contains("you cannot edit this project"),
        "{}",
        reply.next
    );
    let receipts = code_receipts(&state).await;
    assert_eq!(receipts.len(), 1, "{receipts:?}");
    assert!(
        receipts[0].contains("Ollama no, its model uses no file tools"),
        "{}",
        receipts[0]
    );
}

#[tokio::test]
async fn a_room_whose_connection_cannot_be_read_claims_no_file_tools() {
    let state = room("default", |_| {}).await;
    assert_eq!(ollama_edit(&scope(&state).await), CodeEdit::Opened);
    // A connection row its reader refuses: the room's turns cannot be decided.
    state
        .db
        .with_conn(|conn| {
            conn.execute_batch(
                "INSERT INTO external_api_connections \
                 (id, display_name, mention_alias, credential_slug, origin_preset, tools_enabled) \
                 VALUES ('broken', 'Broken', 'broken', 'slug-broken', 'other', 'not-a-switch'); \
                 UPDATE discussions SET connection_id = 'broken' WHERE id = 'room';",
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(ollama_edit(&scope(&state).await), CodeEdit::NoFileTools);
}

#[tokio::test]
#[serial_test::serial(tool_support)]
async fn another_http_agent_of_the_room_is_judged_on_the_model_its_turn_runs() {
    crate::core::model_catalog::set_tool_support_for_test(&[
        (AgentType::Ollama, "big-tools", true),
        (AgentType::Ollama, "small-plain", false),
    ]);
    let tiers = |config: &mut AppConfig| {
        config.agents.model_tiers.ollama.reasoning = Some("big-tools".into());
        config.agents.model_tiers.ollama.default = Some("small-plain".into());
    };
    // The room runs at Reasoning; a turn addressed to Ollama carries the default mode.
    let state = room("reasoning", tiers).await;
    let participant = ollama_edit(&scope(&state).await);
    // Ollama as the room's own agent runs at the room's mode.
    state
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE discussions SET agent = 'Ollama', participants_json = '[\"ClaudeCode\"]' \
                 WHERE id = 'room'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let own = ollama_edit(&scope(&state).await);
    crate::core::model_catalog::set_tool_support_for_test(&[]);
    assert_eq!(participant, CodeEdit::NoFileTools);
    assert_eq!(own, CodeEdit::Opened);
}
