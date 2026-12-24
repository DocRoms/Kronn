//! KT-2451 — a Claude Code room turn that reads its access level starts only at
//! a level someone decided: an unread level, or a project folder over Kronn's
//! data, refuses the turn before any process, and the room says why.
use crate::models::{AgentType, MessageRole, TrustLevel, TrustScope};
use axum::response::IntoResponse;
use std::path::Path;
use std::sync::Arc;

const ROOM: &str = "level-refusal-room";

/// What one turn left: the stand-in's argv, the room's System lines, the outcome.
struct Turn {
    argv: String,
    system: Vec<String>,
    replies: Vec<String>,
    outcome: super::AgentExecutionOutcome,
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

/// One turn of `agent` at Standard through the streaming route, against a
/// stand-in `claude` that logs its argv: in a room of `project`, or in a
/// project-less one working in `workspace` (its own folder when `None`).
/// `unread` drops the per-agent level rows once the level is set.
async fn room_turn(
    agent: &str,
    project: Option<&Path>,
    workspace: Option<&Path>,
    unread: bool,
    language: &str,
) -> Turn {
    let result = r#"{"type":"result","subtype":"success","is_error":false,"result":"done","usage":{"input_tokens":1,"output_tokens":1}}"#;
    room_turn_ending(agent, project, workspace, unread, language, result).await
}

/// [`room_turn`] whose stand-in ends on `result`, its last output line.
async fn room_turn_ending(
    agent: &str,
    project: Option<&Path>,
    workspace: Option<&Path>,
    unread: bool,
    language: &str,
    result: &str,
) -> Turn {
    let bin = tempfile::tempdir().unwrap();
    let log = bin.path().join("argv.log");
    let script = bin.path().join("claude");
    crate::core::test_mode::write_executable(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncat >/dev/null\nprintf '%s\\n' '{result}'\n",
            log.display()
        ),
    );
    let _restore = Restore(
        ["PATH", "KRONN_ACP_ADAPTER_CLAUDE", "KRONN_TEMPLATES_DIR"]
            .into_iter()
            .map(|name| (name, crate::core::child_env::var_os(name)))
            .collect(),
    );
    let search_path = std::env::join_paths(std::iter::once(bin.path().to_path_buf()).chain(
        std::env::split_paths(&crate::core::child_env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();
    crate::core::child_env::set_var("PATH", search_path);
    crate::core::child_env::remove_var("KRONN_ACP_ADAPTER_CLAUDE");
    crate::core::child_env::set_var(
        "KRONN_TEMPLATES_DIR",
        Path::new(crate::BACKEND_DIR).join("../templates"),
    );
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let (agent, language) = (agent.to_owned(), language.to_owned());
    let project = project.map(|path| path.to_string_lossy().into_owned());
    let workspace = workspace.map(|path| path.to_string_lossy().into_owned());
    db.with_conn(move |conn| {
        if let Some(project) = &project {
            conn.execute(
                "INSERT INTO projects (id, name, path, created_at, updated_at)
                 VALUES ('p-level', 'Project', ?1, datetime('now'), datetime('now'))",
                [project],
            )?;
        }
        conn.execute(
            "INSERT INTO discussions (id, project_id, title, agent, language, workspace_path, created_at, updated_at, awaiting_agent, next_message_seq)
             VALUES (?1, ?2, 'Room', ?3, ?4, ?5, datetime('now'), datetime('now'), 1, 2)",
            rusqlite::params![ROOM, project.as_ref().map(|_| "p-level"), agent, language, workspace],
        )?;
        conn.execute(
            "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order)
             VALUES ('u1', ?1, 'User', 'go', '2026-01-01T00:00:00Z', 1)",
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
    tokio::time::timeout(
        std::time::Duration::from_secs(30),
        axum::body::to_bytes(response.into_body(), usize::MAX),
    )
    .await
    .expect("bounded turn")
    .expect("SSE body");
    let messages = state
        .db
        .with_read_conn(|conn| crate::db::discussions::list_messages(conn, ROOM))
        .await
        .unwrap();
    let said_by = |role: MessageRole| -> Vec<String> {
        messages
            .iter()
            .filter(|message| message.role == role)
            .map(|message| message.content.clone())
            .collect()
    };
    let (system, replies) = (said_by(MessageRole::System), said_by(MessageRole::Agent));
    Turn {
        argv: std::fs::read_to_string(&log).unwrap_or_default(),
        system,
        replies,
        outcome: rx.await.unwrap(),
    }
}

/// Refused before any process: one refusal card in the room, in its words.
fn assert_refused(turn: &Turn, words: &str) {
    assert!(turn.argv.is_empty(), "a process started: {}", turn.argv);
    assert!(
        matches!(
            turn.outcome,
            super::AgentExecutionOutcome::PreflightFailed { .. }
        ),
        "{:?}",
        turn.outcome
    );
    assert_eq!(turn.system.len(), 1, "{:?}", turn.system);
    let card = &turn.system[0];
    assert!(card.starts_with("[kronn:agent-error]"), "{card}");
    assert!(card.contains(words), "{card}");
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_room_turn_whose_level_cannot_be_read_starts_nothing_and_says_why() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let project = tempfile::tempdir().unwrap();
    let project = project.path().canonicalize().unwrap();
    let turn = room_turn("ClaudeCode", Some(&project), None, true, "en").await;
    assert_refused(&turn, "could not read this room's access level");
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_room_turn_in_a_project_over_kronns_data_starts_nothing_and_says_why() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let data = crate::core::config::config_dir().unwrap();
    std::fs::create_dir_all(&data).unwrap();
    let data = data.canonicalize().unwrap();
    let turn = room_turn("ClaudeCode", Some(&data), None, false, "fr").await;
    assert_refused(&turn, "chevauche le dossier de données de Kronn");
    assert!(
        !turn.system[0].contains(&*data.to_string_lossy()),
        "{}",
        turn.system[0]
    );
}

#[tokio::test]
#[serial_test::serial] // HOME is process-wide
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_standard_room_turn_still_starts() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let project = tempfile::tempdir().unwrap();
    let project = project.path().canonicalize().unwrap();
    let turn = room_turn("ClaudeCode", Some(&project), None, false, "en").await;
    assert!(
        !turn.argv.is_empty(),
        "{:?} {:?}",
        turn.outcome,
        turn.system
    );
    assert!(
        matches!(turn.outcome, super::AgentExecutionOutcome::Finished { .. }),
        "{:?}",
        turn.outcome
    );
    assert!(turn.system.is_empty(), "{:?}", turn.system);
}

// One rule: an unread level never launches, with or without a project.
#[tokio::test]
#[serial_test::serial] // HOME is process-wide
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_project_less_turn_whose_level_cannot_be_read_starts_nothing() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let turn = room_turn("ClaudeCode", None, None, true, "en").await;
    assert_refused(&turn, "could not read this room's access level");
}

// A project-less room's own folder is not a project folder: under Kronn's data,
// a native agent's turn still reads its level.
#[tokio::test]
#[serial_test::serial] // HOME is process-wide
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_project_less_native_turn_is_not_refused_for_its_folder() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let _on = crate::core::config::test_native_enabled::set(&AgentType::OpenCode, true);
    let folder = crate::core::config::config_dir().unwrap();
    let folder = folder.join("level-room");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let turn = room_turn("OpenCode", None, Some(&folder), false, "en").await;
    // Its level read: Standard, below the Full access it needs.
    assert!(
        matches!(&turn.system[..], [card] if card.contains("Full access")),
        "{:?}",
        turn.system
    );
}

/// KT-2338 — a room turn, a worker's included, cut at the CLI's turn limit
/// posts its answer once, then why it stopped, with no provider error.
#[tokio::test]
#[serial_test::serial] // HOME is process-wide
#[serial_test::serial(acp_adapter_env_toggle, kronn_templates_env)]
async fn a_room_turn_cut_at_its_limit_keeps_its_answer_and_says_why() {
    let _home = crate::agents::runner::ScratchHome::enter();
    let project = tempfile::tempdir().unwrap();
    let project = project.path().canonicalize().unwrap();
    let answer = "The API answers 401 unauthorized, then 429 rate limit exceeded.";
    let result = serde_json::json!({
        "type": "result", "subtype": "error_max_turns", "is_error": true, "result": answer,
    })
    .to_string();
    let turn = room_turn_ending("ClaudeCode", Some(&project), None, false, "en", &result).await;
    let [reply] = &turn.replies[..] else {
        panic!("one reply: {:?} {:?}", turn.replies, turn.system);
    };
    assert_eq!(reply.matches(answer).count(), 1, "{reply}");
    assert!(reply.contains("reached its turn limit"), "{reply}");
    assert!(!reply.contains("provider error"), "{reply}");
    assert!(!reply.contains("/login"), "{reply}");
}
