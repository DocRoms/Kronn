use crate::db::migrations::{run, run_through};
use rusqlite::Connection;

/// KT-1650 (owner decision: existing contacts RE-PAIR) — a contact made before
/// pairing secrets keeps its row but is neither dialled nor admitted, and no
/// public value stands in for the secret it never got.
#[test]
fn contacts_without_pairing_secrets_must_pair_again_on_upgrade() {
    let conn = Connection::open_in_memory().unwrap();
    run_through(&conn, "294_external_api_tools_enabled").unwrap();
    for (id, status) in [
        ("c-acc", "accepted"),
        ("c-pen", "pending"),
        ("c-req", "requested"),
        ("c-ref", "refused"),
    ] {
        conn.execute(
            "INSERT INTO contacts (id, pseudo, kronn_url, invite_code, status, created_at, updated_at)
             VALUES (?1, ?1, 'http://10.0.0.1:3456', ?2, ?3, '2026-11-10T00:00:00Z', '2026-11-10T00:00:00Z')",
            rusqlite::params![id, format!("kronn:{id}@10.0.0.1:3456"), status],
        )
        .unwrap();
    }

    run(&conn).unwrap();

    let status = |id: &str| -> String {
        conn.query_row("SELECT status FROM contacts WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
    };
    assert_eq!(status("c-acc"), "needs_repair");
    assert_eq!(status("c-pen"), "needs_repair");
    assert_eq!(
        status("c-req"),
        "requested",
        "a request never had a secret to lose"
    );
    assert_eq!(status("c-ref"), "refused");
    for id in ["c-acc", "c-pen", "c-req", "c-ref"] {
        assert!(!crate::db::contacts::is_paired(&conn, id).unwrap(), "{id}");
        assert!(
            crate::db::contacts::outbound_secret(&conn, id)
                .unwrap()
                .is_none(),
            "{id}"
        );
    }
    assert!(!crate::db::contacts::dials_outbound(&status("c-acc")));
    for presented in ["", "kronn:c-acc@10.0.0.1:3456"] {
        assert!(
            !matches!(
                crate::db::contacts::authenticate_peer(
                    &conn,
                    "kronn:c-acc@10.0.0.1:3456",
                    presented
                )
                .unwrap(),
                crate::db::contacts::InviteAuth::Accepted(_)
            ),
            "{presented:?}"
        );
    }
}

#[test]
fn migration_156_adopts_one_unambiguous_running_checkpoint() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch("PRAGMA foreign_keys = ON;").unwrap();
    run_through(&conn, "155_shared_runs").unwrap();
    conn.execute_batch(
        "INSERT INTO external_api_connections
            (id, display_name, mention_alias, endpoint, credential_slug, origin_preset)
         VALUES ('router', 'OpenRouter', 'openrouter', 'https://openrouter.ai/api',
                 'router-secret', 'open_router');
         INSERT INTO discussions
            (id, title, agent, created_at, updated_at, partial_response,
             partial_response_started_at, partial_response_agent_type,
             partial_response_model, partial_response_message_id)
         VALUES ('d-upgrade', 'Upgrade', 'Custom', '2026-09-01T09:00:00Z',
                 '2026-09-01T09:00:00Z', 'legacy fragment',
                 '2026-09-01T09:01:00Z', 'Custom', 'z-ai/glm-5.3', 'partial-upgrade');
         INSERT INTO messages
            (id, discussion_id, role, content, timestamp, sort_order, received_at)
         VALUES ('u-upgrade', 'd-upgrade', 'User', 'analyse',
                 '2026-09-01T09:00:00Z', 1, '2026-09-01T09:00:00Z');",
    )
    .unwrap();
    crate::db::agent_dispatch::enqueue(
        &conn,
        crate::db::agent_dispatch::NewAgentDispatchJob {
            id: "job-upgrade",
            discussion_id: "d-upgrade",
            trigger_message_id: "u-upgrade",
            trigger_sort_order: 1,
            dedupe_key: "upgrade",
            agent_override: Some(&crate::models::AgentType::Custom),
            chain_prompt_ids: &[],
            batch_item: None,
            group_id: None,
            group_concurrency_limit: None,
        },
    )
    .unwrap();
    crate::db::agent_dispatch::claim(&conn, "job-upgrade")
        .unwrap()
        .unwrap();
    conn.execute(
        "UPDATE agent_dispatch_jobs SET connection_id = 'router' WHERE id = 'job-upgrade'",
        [],
    )
    .unwrap();

    run(&conn).unwrap();
    let adopted: (Option<String>, Option<String>, Option<String>) = conn
        .query_row(
            "SELECT partial_response_dispatch_id,
                    partial_response_trigger_message_id,
                    partial_response_connection_id
               FROM discussions WHERE id = 'd-upgrade'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(adopted.0.as_deref(), Some("job-upgrade"));
    assert_eq!(adopted.1.as_deref(), Some("u-upgrade"));
    assert_eq!(adopted.2.as_deref(), Some("router"));
}
