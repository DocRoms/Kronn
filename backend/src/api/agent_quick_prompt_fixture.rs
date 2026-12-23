//! Fixtures of the Quick Prompt tool tests, on either side of the crate limit.
use crate::agents::tools::{ToolCall, ToolExecutor, ToolOutcome};
use crate::api::agent_tools::KronnToolExecutor;
use crate::models::QuickPrompt;
use crate::AppState;
use serde_json::{json, Value};
use std::sync::Arc;

pub(crate) fn saved_prompt(id: &str, project_id: Option<&str>) -> QuickPrompt {
    serde_json::from_value(json!({
        "id": id, "name": "Résumé", "icon": "Q", "description": "Summarize a topic",
        "prompt_template": "Summarize {{topic}}", "project_id": project_id,
        "variables": [{"name":"topic","label":"Topic","placeholder":"Kronn","required":true}],
        "agent": "Custom", "connection_id": "saved-provider", "tier": "reasoning",
        "agent_settings": {"model":"saved-model","reasoning_effort":"high","max_tokens":3210},
        "skill_ids": ["skill"], "profile_ids": ["persona"], "directive_ids": ["rule"],
        "created_at":"2026-09-22T00:00:00Z", "updated_at":"2026-09-22T00:00:00Z"
    }))
    .unwrap()
}

pub(crate) async fn state_with_prompts() -> AppState {
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    db.with_conn(|conn| {
        for project in ["a", "b"] {
            conn.execute("INSERT INTO projects (id,name,path,created_at,updated_at) VALUES (?1,?1,?1,'2026-09-22T00:00:00Z','2026-09-22T00:00:00Z')", [project])?;
        }
        for (id, project) in [("general", None), ("room-a", Some("a"))] {
            conn.execute("INSERT INTO discussions (id,title,project_id,created_at,updated_at) VALUES (?1,?1,?2,'2026-09-22T00:00:00Z','2026-09-22T00:00:00Z')", rusqlite::params![id, project])?;
        }
        let connection = serde_json::from_value(json!({
            "id":"saved-provider", "display_name":"Saved provider", "mention_alias":"saved",
            "endpoint":"http://127.0.0.1:1", "credential_slug":"saved", "origin_preset":"other",
            "created_at":"2026-09-22T00:00:00Z", "updated_at":"2026-09-22T00:00:00Z"
        }))?;
        crate::db::external_api_connections::insert(conn, &connection)?;
        for (id, project) in [("global", None), ("qp-a", Some("a")), ("qp-b", Some("b"))] {
            crate::db::quick_prompts::insert_quick_prompt(conn, &saved_prompt(id, project))?;
        }
        // A human let the room without a project write the general resources.
        crate::db::discussion_scope::grant(
            conn,
            "general",
            None,
            crate::models::discussion_scope::ScopeAccess::Plan,
            crate::models::discussion_scope::ScopeGrantSource::General,
            "human", &[],
        )?;
        Ok(())
    }).await.unwrap();
    let mut config = crate::core::config::default_config();
    config.encryption_secret = Some(crate::core::crypto::generate_secret());
    AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(config)),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

pub(crate) async fn call(
    executor: &KronnToolExecutor,
    name: &str,
    arguments: Value,
) -> ToolOutcome {
    executor
        .execute(&ToolCall {
            id: name.into(),
            name: name.into(),
            arguments,
        })
        .await
}

pub(crate) fn assert_discussion_dir_is_scratch(
    home: &crate::agents::runner::ScratchHome,
    child: &str,
) {
    let folder = home.path().join(".kronn/discussions").join(child);
    assert!(folder.is_dir(), "{} was not created", folder.display());
    assert!(
        folder
            .canonicalize()
            .unwrap()
            .starts_with(std::env::temp_dir().canonicalize().unwrap()),
        "{} is outside the temp dir",
        folder.display()
    );
}
