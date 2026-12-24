use super::*;
use crate::api::disc_invite::{open_addressed_turns, wait_for_peer, WaitForPeerQuery};
use crate::db::discussion_sessions;
use axum::extract::Query;
use rusqlite::{params, Connection};
use std::sync::Arc;

struct Room {
    state: AppState,
    claude: i64,
    codex: i64,
    claude_token: String,
}

/// One message to each of the two joined CLIs, posted by a third.
fn post(conn: &Connection, id: &str, sort: i64, role: &str, to: &[i64]) -> anyhow::Result<()> {
    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, content, agent_type, timestamp, sort_order)
         VALUES (?1, 'd', ?2, ?1, 'Vibe', 'now', ?3)",
        params![id, role, sort],
    )?;
    for (position, session) in to.iter().enumerate() {
        conn.execute(
            "INSERT INTO message_targets
                 (message_id, target_kind, agent_type, cli_session_id, position)
             VALUES (?1, 'cli', 'ClaudeCode', ?2, ?3)",
            params![id, session, position as i64],
        )?;
    }
    Ok(())
}

async fn room() -> Room {
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let (claude, codex, claude_token) = db
        .with_conn(|conn| {
            conn.execute(
                "INSERT INTO discussions (id, title, created_at, updated_at)
                 VALUES ('d', 'Room', 'now', 'now'), ('other', 'Other', 'now', 'now')",
                [],
            )?;
            let claude = discussion_sessions::join_disc_session_resumable(
                conn,
                "d",
                "ClaudeCode",
                "claude-1",
            )?;
            let codex = discussion_sessions::join_disc_session(conn, "d", "Codex", "codex-1")?;
            let both = [claude.session_pk, codex];
            post(conn, "m1", 1, "Agent", &both)?;
            post(conn, "m2", 2, "Agent", &both)?;
            post(conn, "human", 3, "User", &both)?;
            Ok((claude.session_pk, codex, claude.resume_token))
        })
        .await
        .unwrap();
    let config = Arc::new(tokio::sync::RwLock::new(
        crate::core::config::default_config(),
    ));
    Room {
        state: AppState::new_defaults(config, db, crate::DEFAULT_MAX_CONCURRENT_AGENTS),
        claude,
        codex,
        claude_token,
    }
}

impl Room {
    async fn sql(&self, sql: &'static str) {
        self.state
            .db
            .with_conn(move |conn| Ok(conn.execute_batch(sql)?))
            .await
            .unwrap();
    }

    async fn owed(&self, session: i64) -> Vec<String> {
        self.state
            .db
            .with_conn(move |conn| open_addressed_turns(conn, "d", session))
            .await
            .unwrap()
            .items
            .into_iter()
            .map(|turn| turn.message_id)
            .collect()
    }

    async fn settle(
        &self,
        session: &str,
        agent: &str,
        ids: &[&str],
    ) -> Result<SettleTurnsReply, String> {
        let reply = settle(
            State(self.state.clone()),
            Path("d".into()),
            Json(SettleTurnsRequest {
                session_id: session.into(),
                agent_type: Some(agent.into()),
                message_ids: ids.iter().map(|id| id.to_string()).collect(),
            }),
        )
        .await
        .0;
        reply.data.ok_or(reply.error.unwrap_or_default())
    }

    async fn count(&self, table: &'static str) -> i64 {
        self.state
            .db
            .with_conn(move |conn| {
                Ok(conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?)
            })
            .await
            .unwrap()
    }
}

#[tokio::test]
async fn pending_without_wait_follows_the_exact_joined_session() {
    use crate::api::disc_invite::list_participants;
    use std::time::Duration;

    let room = room().await;
    room.sql("DELETE FROM messages WHERE discussion_id = 'd'")
        .await;
    let claude = room.claude;
    let codex = room.codex;
    let gaps = || async {
        list_participants(State(room.state.clone()), Path("d".into()))
            .await
            .0
            .data
            .unwrap()
            .into_iter()
            .filter(|p| p.pending_without_wait == Some(true))
            .map(|p| p.id)
            .collect::<Vec<_>>()
    };
    let listen = |since: i64, timeout: u64| {
        wait_for_peer(
            State(room.state.clone()),
            Path("d".into()),
            Query(
                serde_json::from_value::<WaitForPeerQuery>(serde_json::json!({
                    "since_sort_order": since, "timeout_secs": timeout,
                    "exclude_agent_type": "ClaudeCode", "session_id": "claude-1",
                }))
                .unwrap(),
            ),
        )
    };
    // A real background wait is cancelled before a peer writes. The other
    // session has never opened a wait, so its status remains unknown.
    let waiting = tokio::spawn(listen(0, 60));
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let peers = list_participants(State(room.state.clone()), Path("d".into()))
                .await
                .0
                .data
                .unwrap();
            if peers
                .iter()
                .any(|p| p.id == claude && p.activity.as_deref() == Some("listening"))
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    waiting.abort();
    assert!(matches!(waiting.await, Err(error) if error.is_cancelled()));
    room.state
        .db
        .with_conn(move |conn| {
            post(conn, "please", 4, "Agent", &[claude])?;
            conn.execute(
                "INSERT INTO message_cli_authors VALUES ('please', ?1)",
                [codex],
            )?;
            post(conn, "unknown", 5, "Agent", &[codex])
        })
        .await
        .unwrap();
    assert!(gaps().await.is_empty(), "still in grace");
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(31)).await;
    assert_eq!(gaps().await, [claude]);
    assert_eq!(room.owed(claude).await, ["please"]);
    assert_eq!(room.owed(codex).await, ["unknown"]);
    let _peek = listen(5, 0).await;
    assert_eq!(gaps().await, [claude], "a peek is work, not a new wait");
    let received = listen(3, 10).await.0.data.unwrap();
    assert_eq!(
        received
            .messages
            .iter()
            .filter(|m| m.message_id == "please")
            .count(),
        1
    );
    assert!(gaps().await.is_empty(), "rearmed");
    assert!(listen(received.latest_sort_order, 0)
        .await
        .0
        .data
        .unwrap()
        .messages
        .is_empty());
    tokio::time::advance(Duration::from_secs(31)).await;
    assert!(gaps().await.is_empty(), "delivered and reading");
    room.sql("UPDATE discussion_sessions SET activity = NULL WHERE session_id = 'claude-1'")
        .await;
    assert!(
        gaps().await.is_empty(),
        "recent activity protects a working recipient"
    );
    room.state
        .db
        .with_conn(move |conn| post(conn, "later", 7, "Agent", &[claude]))
        .await
        .unwrap();
    assert_eq!(
        gaps().await,
        [claude],
        "a different turn has not been delivered"
    );
    room.settle("claude-1", "ClaudeCode", &["later"])
        .await
        .unwrap();
    assert!(gaps().await.is_empty());
    room.sql("UPDATE discussion_sessions SET last_seen = strftime('%Y-%m-%dT%H:%M:%SZ', 'now', '-601 seconds') WHERE session_id = 'claude-1'").await;
    assert_eq!(
        gaps().await,
        [claude],
        "delivered but silent for ten minutes"
    );
    room.state
        .db
        .with_conn(move |conn| {
            post(conn, "answer", 8, "Agent", &[codex])?;
            conn.execute(
                "UPDATE messages SET reply_to_message_id = 'please' WHERE id = 'answer'",
                [],
            )?;
            conn.execute(
                "INSERT INTO message_cli_authors VALUES ('answer', ?1)",
                [claude],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    assert!(gaps().await.is_empty(), "reply closes the turn");
    assert_eq!(room.count("agent_dispatch_jobs").await, 0);
    assert_eq!(room.count("messages").await, 4);
}

#[tokio::test]
async fn turn_debts_settle_for_one_session_without_posting() {
    let room = room().await;
    let (messages, jobs) = (
        room.count("messages").await,
        room.count("agent_dispatch_jobs").await,
    );

    let first = room
        .settle("claude-1", "ClaudeCode", &["m1", "m2", "m1"])
        .await
        .unwrap();
    assert_eq!((first.settled, first.already_settled), (2, 0));
    assert!(first.refused.is_empty());
    assert_eq!(room.owed(room.claude).await, ["human"]);
    assert_eq!(room.owed(room.codex).await, ["m1", "m2", "human"]);

    // Repeated, it changes nothing.
    let again = room
        .settle("claude-1", "ClaudeCode", &["m1", "m2"])
        .await
        .unwrap();
    assert_eq!((again.settled, again.already_settled), (0, 2));
    assert_eq!(room.count("message_turn_settlements").await, 2);

    // Nothing posted, nobody dispatched, and the peer's wait stays quiet.
    assert_eq!(room.count("messages").await, messages);
    assert_eq!(room.count("agent_dispatch_jobs").await, jobs);
    let wait = wait_for_peer(
        State(room.state.clone()),
        Path("d".into()),
        Query(
            serde_json::from_value::<WaitForPeerQuery>(serde_json::json!({
                "since_sort_order": 3, "timeout_secs": 0,
                "exclude_agent_type": "Codex", "session_id": "codex-1",
            }))
            .unwrap(),
        ),
    )
    .await
    .0
    .data
    .unwrap();
    assert!(wait.messages.is_empty());
}

#[tokio::test]
async fn turn_debts_stay_settled_after_a_reconnection() {
    let room = room().await;
    room.settle("claude-1", "ClaudeCode", &["m1"])
        .await
        .unwrap();
    let token = room.claude_token.clone();
    let resumed = room
        .state
        .db
        .with_conn(move |conn| {
            discussion_sessions::resume_disc_session(conn, "ClaudeCode", &token, "claude-2", None)
        })
        .await
        .unwrap();
    assert_eq!(resumed.session_pk, room.claude);
    assert_eq!(room.owed(room.claude).await, ["m2", "human"]);
    // The previous bridge no longer speaks for the session.
    assert!(room
        .settle("claude-1", "ClaudeCode", &["m2"])
        .await
        .is_err());
    let after = room
        .settle("claude-2", "ClaudeCode", &["m1", "m2"])
        .await
        .unwrap();
    assert_eq!((after.settled, after.already_settled), (1, 1));
}

#[tokio::test]
async fn turn_debts_keep_a_human_turn_and_a_pending_card_open() {
    let room = room().await;
    room.sql(
        "INSERT INTO discussion_questions
             (id, discussion_id, source_message_id, fence_index, question_key,
              payload_json, state, created_at, updated_at)
         VALUES ('q', 'd', 'm2', 0, 'k', '{}', 'pending', 'now', 'now');
         INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order)
         VALUES ('elsewhere', 'other', 'Agent', 'x', 'now', 1);",
    )
    .await;

    let reply = room
        .settle(
            "claude-1",
            "ClaudeCode",
            &["m1", "m2", "human", "elsewhere", "unknown"],
        )
        .await
        .unwrap();
    assert_eq!(reply.settled, 1);
    let refused: Vec<(&str, bool)> = reply
        .refused
        .iter()
        .map(|turn| {
            (
                turn.message_id.as_str(),
                turn.reason.contains("not an open turn"),
            )
        })
        .collect();
    assert_eq!(
        refused,
        [
            ("m2", false),
            ("human", false),
            ("elsewhere", true),
            ("unknown", true)
        ]
    );
    assert_eq!(room.owed(room.claude).await, ["m2", "human"]);
    assert_eq!(
        room.count("discussion_questions WHERE state = 'pending'")
            .await,
        1
    );

    // Answered, the card no longer holds the turn.
    room.sql("UPDATE discussion_questions SET state = 'answered'")
        .await;
    assert_eq!(
        room.settle("claude-1", "ClaudeCode", &["m2"])
            .await
            .unwrap()
            .settled,
        1
    );
}

#[tokio::test]
async fn turn_debts_leave_out_a_message_expecting_no_reply() {
    let room = room().await;
    room.sql("INSERT INTO message_no_reply (message_id) VALUES ('m1')")
        .await;
    assert_eq!(room.owed(room.claude).await, ["m2", "human"]);
    assert_eq!(room.owed(room.codex).await, ["m2", "human"]);
}

#[tokio::test]
async fn turn_debts_refuse_a_session_outside_the_room_and_an_empty_list() {
    let room = room().await;
    for (session, ids) in [
        ("stranger", &["m1"][..]),
        ("claude-1", &[][..]),
        (" ", &["m1"][..]),
    ] {
        assert!(
            room.settle(session, "ClaudeCode", ids).await.is_err(),
            "{session}"
        );
    }
    assert_eq!(room.count("message_turn_settlements").await, 0);
}
