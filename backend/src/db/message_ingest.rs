//! What an agent message carries besides its text, stored in the transaction
//! of the message: its actions, its question cards, an audit validation.

use crate::models::DiscussionMessage;
use anyhow::Result;
use rusqlite::Connection;

fn ingest(
    conn: &Connection,
    discussion_id: &str,
    msg: &DiscussionMessage,
    content: &str,
) -> Result<()> {
    super::discussion_actions::ingest_message_actions(conn, discussion_id, &msg.id, content)?;
    let invalid_cards = super::discussion_questions::ingest_message_questions(
        conn,
        discussion_id,
        &msg.id,
        content,
    )?;
    super::discussion_questions::report_invalid_cards(
        conn,
        &msg.id,
        msg.lint_report.as_ref(),
        invalid_cards,
    )?;
    super::audit_validation::on_agent_message(
        conn,
        discussion_id,
        &msg.id,
        content,
        &msg.timestamp.to_rfc3339(),
    )
}

inventory::submit! { crate::core::uplink::AgentMessageIngest(ingest) }
inventory::submit! {
    crate::core::uplink::MessageQuestionIngest(super::discussion_questions::ingest_message_questions)
}
inventory::submit! {
    crate::core::uplink::PageActionIngest(super::live_page_actions::ingest_page_actions)
}

#[cfg(test)]
mod tests {
    use crate::db::audit_validation::{effective_completion, record};
    use rusqlite::{params, Connection};

    fn conn() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrations::run(&conn).unwrap();
        conn.execute(
            "INSERT INTO projects (id, name, path, created_at, updated_at)
             VALUES ('p1', 'P', '/tmp/p1', '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
        conn
    }

    fn discussion(conn: &Connection, id: &str, title: &str, created: &str, archived: bool) {
        conn.execute(
            "INSERT INTO discussions (id, project_id, title, agent, language, created_at, updated_at, archived)
             VALUES (?1, 'p1', ?2, 'ClaudeCode', 'fr', ?3, ?3, ?4)",
            params![id, title, created, archived],
        )
        .unwrap();
    }

    fn completed_run(conn: &Connection, id: &str, started: &str, disc: &str) {
        let started = chrono::DateTime::parse_from_rfc3339(started)
            .unwrap()
            .with_timezone(&chrono::Utc);
        crate::db::audit_runs::insert_running(conn, id, "p1", "Full", "ClaudeCode", started)
            .unwrap();
        crate::db::audit_runs::complete(
            conn,
            id,
            started,
            "Completed",
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            100,
            None,
            None,
        )
        .unwrap();
        crate::db::audit_runs::set_validation_discussion(conn, id, disc).unwrap();
    }

    #[test]
    fn inserting_an_agent_message_stamps_the_run_through_the_real_write_path() {
        let conn = conn();
        discussion(
            &conn,
            "d1",
            "Validation audit AI",
            "2026-08-28T20:00:00+00:00",
            false,
        );
        completed_run(&conn, "r1", "2026-08-28T19:00:00+00:00", "d1");
        let mut msg: crate::models::DiscussionMessage = serde_json::from_value(serde_json::json!({
            "id": "m-signal", "role": "Agent", "content": "Fin.\nKRONN:VALIDATION_COMPLETE",
            "timestamp": "2026-08-28T21:37:00Z", "tokens_used": 0
        }))
        .unwrap();
        crate::db::discussions::insert_message(&conn, "d1", &msg).unwrap();
        msg.id = "m-later".into();
        msg.content = "Commit pushed for PR #34".into();
        crate::db::discussions::insert_message(&conn, "d1", &msg).unwrap();
        let stored = record(&conn, "r1").unwrap();
        assert_eq!(stored.completed_message_id.as_deref(), Some("m-signal"));
        assert_eq!(
            effective_completion(&conn, "r1", "d1")
                .unwrap()
                .map(|c| c.0)
                .as_deref(),
            Some("m-signal")
        );
    }
}
