//! KT-2056 — a refused provider is not called again at every message.

use super::{forget_refusal_after_success, hold_refused_turn};
use crate::api::discussions::agent_fallback::intercept_failed_turn_among;
use crate::core::agent_fallback as fallback;
use crate::db::agent_dispatch::AgentDispatchJob;
use crate::models::MessageRole;
use std::sync::Arc;

const ROOM: &str = "d-hold";
const QUOTA: &str = "[Agent provider error] monthly usage limit reached (HTTP 429)";
const RATE: &str = "[Agent provider error] 429 Too Many Requests: rate limit exceeded";
const LOGIN: &str = "[Agent provider error] 401 Unauthorized: invalid API key";

/// A room of `agent` whose fallback is « none ».
async fn room(agent: &str, connection: Option<&'static str>) -> crate::AppState {
    let db = Arc::new(crate::db::Database::open_in_memory().unwrap());
    let agent = agent.to_string();
    db.with_conn(move |conn| {
        for id in ["conn-a", "conn-b"] {
            conn.execute(
                "INSERT INTO external_api_connections
                 (id, display_name, mention_alias, credential_slug, origin_preset)
                 VALUES (?1, ?1, ?1, ?1, 'other')",
                [id],
            )?;
        }
        conn.execute(
            "INSERT INTO discussions
             (id, title, agent, connection_id, language, created_at, updated_at, awaiting_agent)
             VALUES (?1, 'Review', ?2, ?3, 'fr', datetime('now'), datetime('now'), 1)",
            rusqlite::params![ROOM, agent, connection],
        )?;
        for mode in [
            crate::models::FallbackMode::Eco,
            crate::models::FallbackMode::Standard,
            crate::models::FallbackMode::Advanced,
        ] {
            fallback::set_discussion_override(conn, ROOM, mode, Some(&[]))?;
        }
        Ok(())
    })
    .await
    .unwrap();
    crate::AppState::new_defaults(
        Arc::new(tokio::sync::RwLock::new(
            crate::core::config::default_config(),
        )),
        db,
        crate::DEFAULT_MAX_CONCURRENT_AGENTS,
    )
}

/// A claimed dispatch for turn `turn`, triggered by a message of `role`.
async fn turn_of(
    state: &crate::AppState,
    turn: i64,
    role: &'static str,
    key: &'static str,
    connection: Option<&'static str>,
) -> AgentDispatchJob {
    state
        .db
        .with_conn(move |conn| {
            let now = chrono::Utc::now().to_rfc3339();
            let (trigger, id) = (format!("u{turn}"), format!("job-{turn}"));
            let order = turn * 10;
            conn.execute(
                "UPDATE agent_dispatch_jobs SET status = 'Failed' WHERE status = 'Running'",
                [],
            )?;
            conn.execute(
                "INSERT INTO messages
                 (id, discussion_id, role, content, timestamp, sort_order, received_at)
                 VALUES (?1, ?2, ?3, 'on en est où ?', ?4, ?5, ?4)",
                rusqlite::params![trigger, ROOM, role, now, order],
            )?;
            conn.execute(
                "UPDATE discussions SET awaiting_agent = 1, next_message_seq = ?1 + 1",
                [order],
            )?;
            crate::db::agent_dispatch::enqueue(
                conn,
                crate::db::agent_dispatch::NewAgentDispatchJob {
                    id: &id,
                    discussion_id: ROOM,
                    trigger_message_id: &trigger,
                    trigger_sort_order: order,
                    dedupe_key: &format!("{key}{turn}"),
                    agent_override: None,
                    chain_prompt_ids: &[],
                    batch_item: None,
                    group_id: None,
                    group_concurrency_limit: None,
                },
            )?;
            conn.execute(
                "UPDATE agent_dispatch_jobs SET connection_id = ?2 WHERE id = ?1",
                rusqlite::params![id, connection],
            )?;
            crate::db::agent_dispatch::claim(conn, &id)?
                .ok_or_else(|| anyhow::anyhow!("dispatch was not claimable"))
        })
        .await
        .unwrap()
}

async fn cards(state: &crate::AppState) -> Vec<serde_json::Value> {
    let messages = state
        .db
        .with_read_conn(|conn| crate::db::discussions::list_messages(conn, ROOM))
        .await
        .unwrap();
    messages
        .iter()
        .filter(|message| message.role == MessageRole::System)
        .filter_map(|message| message.content.strip_prefix("[kronn:agent-error]\n"))
        .map(|json| serde_json::from_str(json).unwrap())
        .collect()
}

async fn refuse(state: &crate::AppState, job: &AgentDispatchJob, words: &str) {
    assert!(
        !intercept_failed_turn_among(state, job, words, Some(vec![])).await,
        "no fallback takes the turn"
    );
}

#[tokio::test]
async fn a_refused_agent_without_a_fallback_is_not_called_at_every_message() {
    let state = room("OpenCode", None).await;
    let first = turn_of(&state, 1, "User", "t", None).await;
    assert!(
        !hold_refused_turn(&state, &first).await,
        "nothing refused yet"
    );
    refuse(&state, &first, QUOTA).await;

    // Reports of other agents: one card for all of them.
    for turn in 2..5 {
        let job = turn_of(&state, turn, "Agent", "t", None).await;
        assert!(hold_refused_turn(&state, &job).await, "turn {turn}");
    }
    let shown = cards(&state).await;
    assert_eq!(shown.len(), 1, "{shown:?}");
    let summary = shown[0]["summary"].as_str().unwrap();
    assert!(
        summary.starts_with("OpenCode est en pause jusqu'au "),
        "{summary}"
    );
    assert_eq!(shown[0]["retry_dispatch_id"], "job-2");
    let (status, kind, awaiting) = state
        .db
        .with_read_conn(|conn| {
            Ok(conn.query_row(
                "SELECT status, failure_kind, (SELECT awaiting_agent FROM discussions)
                 FROM agent_dispatch_jobs WHERE id = 'job-4'",
                [],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, bool>(2)?,
                    ))
                },
            )?)
        })
        .await
        .unwrap();
    assert_eq!(
        (status.as_str(), kind.as_str(), awaiting),
        ("Failed", "quota_exhausted", false)
    );

    // A person is always answered, and their Retry reaches the provider.
    let person = turn_of(&state, 5, "User", "t", None).await;
    assert!(hold_refused_turn(&state, &person).await);
    assert_eq!(cards(&state).await.len(), 2);
    let retry = turn_of(&state, 6, "User", "retry:", None).await;
    assert!(!hold_refused_turn(&state, &retry).await);
    // The provider answers it: the next turn starts at once.
    forget_refusal_after_success(&state, &retry).await;
    let next = turn_of(&state, 7, "Agent", "t", None).await;
    assert!(!hold_refused_turn(&state, &next).await);
}

#[tokio::test]
async fn an_expired_refusal_holds_nothing_and_a_new_one_renews_it() {
    let state = room("OpenCode", None).await;
    let first = turn_of(&state, 1, "User", "t", None).await;
    refuse(&state, &first, RATE).await;
    state
        .db
        .with_conn(|conn| {
            conn.execute(
                "UPDATE agent_fallback_cooldowns SET until = ?1",
                [(chrono::Utc::now() - chrono::Duration::seconds(1)).to_rfc3339()],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    let second = turn_of(&state, 2, "Agent", "t", None).await;
    assert!(!hold_refused_turn(&state, &second).await);
    refuse(&state, &second, RATE).await;
    let third = turn_of(&state, 3, "Agent", "t", None).await;
    assert!(hold_refused_turn(&state, &third).await);
}

/// Kronn cannot see a login made in a terminal: a person's message tries it.
#[tokio::test]
async fn a_person_is_not_held_by_a_refused_login() {
    let state = room("OpenCode", None).await;
    let first = turn_of(&state, 1, "User", "t", None).await;
    refuse(&state, &first, LOGIN).await;
    let report = turn_of(&state, 2, "Agent", "t", None).await;
    assert!(hold_refused_turn(&state, &report).await);
    let person = turn_of(&state, 3, "User", "t", None).await;
    assert!(!hold_refused_turn(&state, &person).await);
}

#[tokio::test]
async fn a_refused_connection_holds_only_itself_until_it_is_edited() {
    let state = room("Custom", Some("conn-a")).await;
    let first = turn_of(&state, 1, "User", "t", Some("conn-a")).await;
    refuse(&state, &first, QUOTA).await;
    let same = turn_of(&state, 2, "Agent", "t", Some("conn-a")).await;
    assert!(hold_refused_turn(&state, &same).await);
    let other = turn_of(&state, 3, "Agent", "t", Some("conn-b")).await;
    assert!(!hold_refused_turn(&state, &other).await);
    state
        .db
        .with_conn(|conn| {
            let connection = crate::db::external_api_connections::get(conn, "conn-a")?;
            crate::db::external_api_connections::update(conn, &connection.expect("conn-a"))
        })
        .await
        .unwrap();
    let after = turn_of(&state, 4, "Agent", "t", Some("conn-a")).await;
    assert!(!hold_refused_turn(&state, &after).await);
}

/// A failure of the work, or an outage, is not a refusal of the account.
#[tokio::test]
async fn an_outage_or_a_failed_task_holds_no_later_turn() {
    let state = room("OpenCode", None).await;
    for (turn, words) in [
        (1, "error: test failed, 3 assertions"),
        (3, "503 service unavailable"),
    ] {
        let job = turn_of(&state, turn, "User", "t", None).await;
        super::record_refusal(
            &state,
            &job,
            fallback::classify_trigger(words).unwrap_or(fallback::Trigger::Outage),
            words,
        )
        .await;
        let next = turn_of(&state, turn + 1, "Agent", "t", None).await;
        assert!(!hold_refused_turn(&state, &next).await, "{words}");
    }
}
