//! KT-2451 — a Claude Code room turn that reads its access level starts only at
//! a level someone decided: an unread level, or a project folder over Kronn's
//! data, refuses the turn before any process, and the room says why.
use crate::models::{MessageRole, TrustLevel, TrustScope};
use axum::response::IntoResponse;
use std::path::Path;
use std::sync::Arc;

const ROOM: &str = "level-refusal-room";

/// What one turn left: the stand-in's argv, the room's System lines, the outcome.
struct Turn {
    argv: String,
    system: Vec<String>,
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

/// One Claude Code turn at Standard in a room of `project`, through the streaming
/// route, against a stand-in `claude` that logs its argv. `unread` drops the
/// per-agent level rows once the level is set.
async fn claude_turn(project: &Path, unread: bool, language: &str) -> Turn {
    let bin = tempfile::tempdir().unwrap();
    let log = bin.path().join("argv.log");
    let script = bin.path().join("claude");
    std::fs::write(
        &script,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncat >/dev/null\nprintf '%s\\n' '{{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\",\"usage\":{{\"input_tokens\":1,\"output_tokens\":1}}}}'\n",
            log.display()
        ),
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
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
    let (project, language) = (project.to_string_lossy().into_owned(), language.to_owned());
    db.with_conn(move |conn| {
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p-level', 'Project', ?1, datetime('now'), datetime('now'))",
            [&project],
        )?;
        conn.execute(
            "INSERT INTO discussions (id, project_id, title, agent, language, created_at, updated_at, awaiting_agent, next_message_seq)
             VALUES (?1, 'p-level', 'Room', 'ClaudeCode', ?2, datetime('now'), datetime('now'), 1, 2)",
            [ROOM, &language],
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
    let system = state
        .db
        .with_read_conn(|conn| crate::db::discussions::list_messages(conn, ROOM))
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.role == MessageRole::System)
        .map(|message| message.content)
        .collect();
    Turn {
        argv: std::fs::read_to_string(&log).unwrap_or_default(),
        system,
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
    let turn = claude_turn(&project.path().canonicalize().unwrap(), true, "en").await;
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
    let turn = claude_turn(&data, false, "fr").await;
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
    let turn = claude_turn(&project.path().canonicalize().unwrap(), false, "en").await;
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
