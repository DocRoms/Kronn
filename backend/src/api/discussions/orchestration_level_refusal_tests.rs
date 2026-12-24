//! KT-2451 — a debate turn that reads its access level runs only at a level
//! someone decided: an unread level, or a project folder over Kronn's data,
//! starts no process for that agent, the room shows why, and the other debaters
//! go on.
use crate::models::{
    AgentType, ExternalApiConnection, ExternalApiConnectionPreset, MessageRole,
    OrchestrationParticipant, OrchestrationRequest, TrustLevel, TrustScope,
};
use axum::response::IntoResponse;
use http_body_util::BodyExt;
use std::path::Path;
use std::sync::Arc;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ROOM: &str = "debate-level-room";

/// What one debate left: the stand-in's argv, the room's refusal cards, and
/// the replies of the HTTP debater.
struct Debate {
    argv: String,
    cards: Vec<String>,
    http_replies: usize,
    /// Why the HTTP debater's model reads unavailable afterwards, if it does.
    http_model: Option<crate::models::ModelUnavailableReason>,
}

struct Restore(Vec<(&'static str, Option<std::ffi::OsString>)>);

impl Drop for Restore {
    fn drop(&mut self) {
        for (name, value) in &self.0 {
            match value {
                Some(value) => crate::core::child_env::set_var(name, value),
                None => crate::core::child_env::remove_var(name),
            }
        }
    }
}

fn http_debater(endpoint: String) -> ExternalApiConnection {
    let now = chrono::Utc::now();
    ExternalApiConnection {
        id: "c-http".into(),
        display_name: "c-http".into(),
        mention_alias: "c-http".into(),
        endpoint: Some(endpoint),
        credential_slug: "credential-c-http".into(),
        origin_preset: ExternalApiConnectionPreset::Other,
        economy_model: None,
        default_model: Some("model-h".into()),
        reasoning_model: None,
        created_at: now,
        updated_at: now,
        image_model: None,
        video_model: None,
        decision_model: None,
        tools_enabled: None,
        media_endpoint: None,
    }
}

/// A one-round debate at Standard in a room of `project`, after one earlier
/// message, between an HTTP debater and Claude Code (a stand-in that logs its
/// argv), through the route.
/// `unread` drops the per-agent level rows once the level is set.
async fn claude_debate(project: &Path, unread: bool, language: &str) -> Debate {
    let debate = debate_answered(project, unread, language, false).await;
    assert!(debate.http_replies > 0);
    debate
}

/// `refused`: the HTTP model's first answer is cut, then it is refused (410).
async fn debate_answered(project: &Path, unread: bool, language: &str, refused: bool) -> Debate {
    let bin = tempfile::tempdir().unwrap();
    let log = bin.path().join("argv.log");
    let script = bin.path().join("claude");
    crate::core::test_mode::write_executable(
        &script,
        format!(
            "#!/bin/sh\n[ \"$1\" = --version ] && {{ echo '2.1.0 (Claude Code)'; exit 0; }}\nprintf '%s\\n' \"$*\" >> '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}'\n",
            log.display()
        ),
    );
    let _restore = Restore(
        ["PATH", "KRONN_ACP_ADAPTER_CLAUDE", "KRONN_TEMPLATES_DIR"]
            .into_iter()
            .map(|name| (name, crate::core::child_env::var_os(name)))
            .collect(),
    );
    // The stand-in alone: the debate's detection probes every `claude` on PATH.
    let search_path = std::env::join_paths(
        std::iter::once(bin.path().to_path_buf())
            .chain(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(std::path::PathBuf::from)),
    )
    .unwrap();
    crate::core::child_env::set_var("PATH", search_path);
    crate::core::child_env::remove_var("KRONN_ACP_ADAPTER_CLAUDE");
    crate::core::child_env::set_var(
        "KRONN_TEMPLATES_DIR",
        Path::new(crate::BACKEND_DIR).join("../templates"),
    );
    let server = MockServer::start().await;
    if refused {
        for (answer, times) in [(200, 1), (410, u64::MAX)] {
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(answer).set_body_string(""))
                .up_to_n_times(times)
                .mount(&server)
                .await;
        }
    }
    let frame = serde_json::json!({"choices":[{"index":0,"delta":{"content":"http says"}}]});
    Mock::given(method("POST"))
        .and(path("/v1/chat/completions"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_string(format!("data: {frame}\n\ndata: [DONE]\n\n")),
        )
        .mount(&server)
        .await;
    let connection = http_debater(server.uri());
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let (project, language) = (project.to_string_lossy().into_owned(), language.to_owned());
    db.with_conn(move |conn| {
        crate::db::external_api_connections::insert(conn, &connection)?;
        crate::db::model_catalog::reconcile_live(
            conn,
            &crate::db::model_catalog::http_runtime_target_id("c-http"),
            &AgentType::Custom,
            &[crate::db::model_catalog::DiscoveredModel {
                model_id: "model-h".into(),
                display_name: "model-h".into(),
                resolved_model: None,
                description: None,
                capabilities: vec!["chat".into()],
                reasoning_modes: Vec::new(),
                default_reasoning_mode: None,
            }],
        )?;
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p-debate', 'Project', ?1, datetime('now'), datetime('now'))",
            [&project],
        )?;
        conn.execute(
            "INSERT INTO discussions (id, project_id, title, agent, language, created_at, updated_at, next_message_seq)
             VALUES (?1, 'p-debate', 'Room', 'ClaudeCode', ?2, datetime('now'), datetime('now'), 2)",
            [ROOM, &language],
        )?;
        conn.execute(
            "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order)
             VALUES ('u0', ?1, 'User', 'a or b', '2026-01-01T00:00:00Z', 0),
                    ('u1', ?1, 'User', 'which one?', '2026-01-01T00:00:01Z', 1)",
            [ROOM],
        )?;
        crate::db::trust::set_level(conn, TrustScope::Room, Some(ROOM), TrustLevel::Standard, "t")?;
        if unread {
            conn.execute_batch("DROP TABLE trust_agent_levels")?;
        }
        Ok(())
    })
    .await
    .unwrap();
    let state = crate::AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        )),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    );
    let participant = |agent_type, connection_id: Option<&str>| OrchestrationParticipant {
        agent_type,
        connection_id: connection_id.map(str::to_owned),
    };
    let response = super::orchestrate(
        axum::extract::State(state.clone()),
        axum::extract::Path(ROOM.into()),
        axum::Json(OrchestrationRequest {
            agents: vec![
                participant(AgentType::Custom, Some("c-http")),
                participant(AgentType::ClaudeCode, None),
            ],
            max_rounds: Some(1),
            skill_ids: vec![],
            profile_ids: vec![],
            directive_ids: vec![],
        }),
    )
    .await
    .into_response();
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(60),
        response.into_body().collect(),
    )
    .await
    .expect("bounded debate")
    .unwrap()
    .to_bytes();
    let messages = state
        .db
        .with_read_conn(|conn| crate::db::discussions::list_messages(conn, ROOM))
        .await
        .unwrap();
    let http_replies = messages
        .iter()
        .filter(|m| m.agent_type == Some(AgentType::Custom) && m.content.contains("http says"))
        .count();
    assert!(!body.is_empty());
    let http_model = state
        .db
        .with_conn(|conn| crate::db::model_catalog::list_for_target(conn, "http:c-http"))
        .await
        .unwrap()
        .remove(0)
        .unavailable_reason;
    Debate {
        argv: std::fs::read_to_string(&log).unwrap_or_default(),
        cards: messages
            .into_iter()
            .filter(|message| message.role == MessageRole::System)
            .map(|message| message.content)
            .filter(|content| content.starts_with("[kronn:agent-error]"))
            .collect(),
        http_replies,
        http_model,
    }
}

/// KT-2058 — a model refused once its debate turn had started is remembered on
/// its connection; an answered one is not flagged.
#[tokio::test]
#[serial_test::serial] // HOME is process-wide
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_model_refused_during_a_debate_turn_is_remembered() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let project = tempfile::tempdir().unwrap();
    let project = project.path().canonicalize().unwrap();
    let debate = debate_answered(&project, false, "en", true).await;
    assert_eq!(debate.http_replies, 0);
    assert_eq!(
        debate.http_model,
        Some(crate::models::ModelUnavailableReason::NotFound)
    );
    let answered = claude_debate(&project, false, "en").await;
    assert_eq!(answered.http_model, None);
}

/// Claude Code started nothing, and the room holds one refusal card in its words.
fn assert_refused(debate: &Debate, words: &str) {
    assert!(debate.argv.is_empty(), "a process started: {}", debate.argv);
    assert_eq!(debate.cards.len(), 1, "{:?}", debate.cards);
    assert!(debate.cards[0].contains(words), "{}", debate.cards[0]);
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_debate_turn_whose_level_cannot_be_read_starts_nothing_and_says_why() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let project = tempfile::tempdir().unwrap();
    let debate = claude_debate(&project.path().canonicalize().unwrap(), true, "en").await;
    assert_refused(&debate, "could not read this room's access level");
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_debate_turn_in_a_project_over_kronns_data_starts_nothing_and_says_why() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let data = crate::core::config::config_dir().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let data = data.canonicalize().unwrap();
    let debate = claude_debate(&data, false, "fr").await;
    assert_refused(&debate, "chevauche le dossier de données de Kronn");
    assert!(!debate.cards[0].contains(&*data.to_string_lossy()));
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_standard_debate_turn_still_runs() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let project = tempfile::tempdir().unwrap();
    let debate = claude_debate(&project.path().canonicalize().unwrap(), false, "en").await;
    // The summary of the earlier message, its round and the synthesis.
    assert_eq!(debate.argv.lines().count(), 3, "{}", debate.argv);
    assert!(debate.cards.is_empty(), "{:?}", debate.cards);
    assert_eq!(debate.http_replies, 1);
}
