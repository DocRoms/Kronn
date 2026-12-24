//! KT-2451 — every reader of a room's code access says what an HTTP model of
//! the room does as its turn runs: the scope, the grant receipts and replies.
use super::*;
use crate::core::config::default_config;
use crate::db::discussion_scope::Filed;
use crate::db::Database;
use crate::models::discussion_scope::{CodeEdit, FileScopeRequest, ReadEdit};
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

#[tokio::test]
async fn requesting_an_existing_checkout_by_path_only_files_missing_access() {
    let state = room("default", |_| {}).await;
    let ask = |path: &str, access| {
        file_request(
            State(state.clone()),
            None,
            Path("room".into()),
            Json(FileScopeRequest {
                project: path.to_owned(),
                access,
                reason: "review".into(),
            }),
        )
    };
    let (_, Json(primary)) = ask("/tmp/app", ScopeAccess::Read).await;
    let primary = primary.data.unwrap();
    assert_eq!(primary.status, "already_granted");
    assert_eq!(primary.access, Some(ScopeAccess::Code));
    assert!(primary.request_ref.is_none());
    state
        .db
        .with_conn(|conn| {
            discussion_scope::grant(
                conn,
                "room",
                Some("infra"),
                ScopeAccess::Plan,
                crate::models::discussion_scope::ScopeGrantSource::Link,
                "human",
                &[],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let (_, Json(linked)) = ask("/tmp/infra/", ScopeAccess::Read).await;
    let linked = linked.data.unwrap();
    assert_eq!(linked.status, "already_granted");
    assert_eq!(linked.access, Some(ScopeAccess::Plan));
    assert!(linked.request_ref.is_none());
    assert!(scope(&state).await.requests.is_empty());

    let (_, Json(upgrade)) = ask("/tmp/infra", ScopeAccess::Code).await;
    assert_eq!(upgrade.data.unwrap().status, "pending");
    let pending = scope(&state).await.requests;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].project_id.as_deref(), Some("infra"));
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
    at_full(&state).await;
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

async fn run(state: &AppState, sql: &'static str) {
    state
        .db
        .with_conn(move |conn| Ok(conn.execute_batch(sql)?))
        .await
        .unwrap();
}

async fn at_full(state: &AppState) {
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
}

fn access_of(scope: &DiscussionScope, agent: AgentType) -> (CodeEdit, ReadEdit) {
    let each = scope
        .code_access
        .iter()
        .find(|each| each.agent == agent)
        .unwrap();
    (each.edit, each.read)
}

/// Unknown keeps the tools: marking an agent tool-less hides what it edits at Full.
#[tokio::test]
async fn a_room_that_cannot_be_read_keeps_every_http_agents_tools() {
    let state = room("default", |_| {}).await;
    at_full(&state).await;
    let before = access_of(&scope(&state).await, AgentType::Ollama);
    assert_eq!(before.1, ReadEdit::EveryProjectTools);
    // A connection row its reader refuses.
    run(
        &state,
        "INSERT INTO external_api_connections \
         (id, display_name, mention_alias, credential_slug, origin_preset, tools_enabled) \
         VALUES ('broken', 'Broken', 'broken', 'slug-broken', 'other', 'not-a-switch'); \
         UPDATE discussions SET connection_id = 'broken' WHERE id = 'room';",
    )
    .await;
    assert_eq!(access_of(&scope(&state).await, AgentType::Ollama), before);
}

/// A connection gone is tool-less for its route only: here the bare one is too.
#[tokio::test]
async fn a_deleted_connection_holds_only_the_agent_it_served() {
    let state = room("default", |config| {
        config.agents.lite_llm.tools_enabled = Some(false)
    })
    .await;
    run(
        &state,
        "PRAGMA foreign_keys=OFF; \
         UPDATE discussions SET agent = 'LiteLlm', connection_id = 'gone' WHERE id = 'room'; \
         PRAGMA foreign_keys=ON;",
    )
    .await;
    let scope = scope(&state).await;
    assert_eq!(
        access_of(&scope, AgentType::LiteLlm).0,
        CodeEdit::NoFileTools
    );
    assert_eq!(access_of(&scope, AgentType::Ollama).0, CodeEdit::Opened);
}

/// Another agent is reached through any connection that serves it: one with
/// tools keeps them, whatever the agent's own setting says.
#[tokio::test]
async fn a_connection_with_tools_keeps_its_agents_tools() {
    let state = room("default", |config| {
        config.agents.lite_llm.tools_enabled = Some(false)
    })
    .await;
    run(
        &state,
        "UPDATE discussions SET participants_json = '[\"LiteLlm\"]' WHERE id = 'room';",
    )
    .await;
    assert_eq!(
        access_of(&scope(&state).await, AgentType::LiteLlm).0,
        CodeEdit::NoFileTools
    );
    run(
        &state,
        "INSERT INTO external_api_connections \
         (id, display_name, mention_alias, endpoint, credential_slug, origin_preset, tools_enabled) \
         VALUES ('corp', 'Corp', 'corp', 'http://127.0.0.1:1', 'slug-corp', 'litellm', 1);",
    )
    .await;
    assert_eq!(
        access_of(&scope(&state).await, AgentType::LiteLlm).0,
        CodeEdit::Opened
    );
}

/// An agent that asks from outside the room's agents is judged too.
#[tokio::test]
async fn a_requester_outside_the_room_learns_it_cannot_edit() {
    let state = room("default", tools_off).await;
    at_full(&state).await;
    run(
        &state,
        "UPDATE discussions SET participants_json = '[]' WHERE id = 'room';",
    )
    .await;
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
                "@Ollama",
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
    let receipts = code_receipts(&state).await;
    assert!(
        receipts[0].contains("Ollama cannot edit it yet: its model uses no file tools"),
        "{}",
        receipts[0]
    );
}

/// Held only when every route is tool-less at every mode: an addressed turn
/// takes the bare route or any connection, at any mode.
#[tokio::test]
#[serial_test::serial(tool_support)]
async fn an_http_agent_is_held_only_when_every_route_at_every_mode_is_tool_less() {
    crate::core::model_catalog::set_tool_support_for_test(&[
        (AgentType::Ollama, "big-tools", true),
        (AgentType::Ollama, "small-plain", false),
    ]);
    let state = room("default", |config| {
        let tiers = &mut config.agents.model_tiers.ollama;
        for tier in [&mut tiers.economy, &mut tiers.default, &mut tiers.reasoning] {
            *tier = Some("small-plain".into());
        }
    })
    .await;
    let every_mode_plain = ollama_edit(&scope(&state).await);
    let mut config = state.config.write().await;
    config.agents.model_tiers.ollama.reasoning = Some("big-tools".into());
    drop(config);
    let reasoning_tooled = ollama_edit(&scope(&state).await);
    // The room's LiteLLM on a tool-less connection: `@litellm` takes the bare route.
    run(
        &state,
        "INSERT INTO external_api_connections \
         (id, display_name, mention_alias, endpoint, credential_slug, origin_preset, tools_enabled) \
         VALUES ('plain', 'Plain', 'plain', 'http://127.0.0.1:1', 'slug-plain', 'litellm', 0); \
         UPDATE discussions SET agent = 'LiteLlm', connection_id = 'plain' WHERE id = 'room';",
    )
    .await;
    let own_on_plain = access_of(&scope(&state).await, AgentType::LiteLlm).0;
    crate::core::model_catalog::set_tool_support_for_test(&[]);
    assert_eq!(
        (every_mode_plain, reasoning_tooled, own_on_plain),
        (CodeEdit::NoFileTools, CodeEdit::Opened, CodeEdit::Opened)
    );
}
