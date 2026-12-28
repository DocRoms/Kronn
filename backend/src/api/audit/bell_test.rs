//! KT-2724 — a finished audit stays in the bell until it is validated.

use super::*;
use chrono::{DateTime, Duration, Utc};
use rusqlite::params;

fn now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-11-10T12:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
}

fn at(minutes_ago: i64) -> String {
    (now() - Duration::minutes(minutes_ago)).to_rfc3339()
}

fn db() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    crate::db::migrations::run(&conn).unwrap();
    conn
}

fn in_flight() -> AuditProgress {
    serde_json::from_value(serde_json::json!({
        "project_id": "p1", "phase": "auditing", "step_index": 3, "total_steps": 10,
        "started_at": at(2), "kind": "full",
    }))
    .unwrap()
}

fn seed_running_turn(conn: &Connection) {
    conn.execute(
        "INSERT INTO agent_dispatch_jobs
           (id, discussion_id, trigger_message_id, trigger_sort_order, dedupe_key,
            chain_prompt_ids_json, status, available_at, created_at, updated_at)
         VALUES ('job', 'val', 'm-val', 1, 'd', '[]', 'Running', ?1, ?1, ?1)",
        [at(1)],
    )
    .unwrap();
}

fn seed_finished_audit(conn: &Connection, path: &std::path::Path) {
    conn.execute(
        "INSERT INTO projects (id, name, path, created_at, updated_at) VALUES ('p1', 'Kronn', ?1, ?2, ?2)",
        params![path.to_string_lossy(), at(500)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO discussions (id, title, project_id, created_at, updated_at)
         VALUES ('val', 'Validation audit AI', 'p1', ?1, ?1)",
        [at(500)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order)
         VALUES ('m-val', 'val', 'User', 'go', ?1, 1)",
        [at(500)],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO audit_runs (id, project_id, kind, status, agent_type, started_at, ended_at,
                                 validation_discussion_id)
         VALUES ('run', 'p1', 'Full', 'Completed', 'ClaudeCode', ?1, ?2, 'val')",
        params![at(90), at(40)],
    )
    .unwrap();
}

/// A finished audit waits for its owner: first in the discussion, with the
/// questions counted, then on the Audit tab, until it is validated.
#[test]
fn a_finished_audit_waits_in_the_bell_until_it_is_validated() {
    let dir = tempfile::tempdir().unwrap();
    let conn = db();
    seed_finished_audit(&conn, dir.path());
    for index in 0..2 {
        conn.execute(
            "INSERT INTO discussion_questions (id, discussion_id, source_message_id, fence_index,
                                               question_key, payload_json, created_at, updated_at)
             VALUES (?1, 'val', 'm-val', ?2, ?1, '{}', ?3, ?3)",
            params![format!("q{index}"), index, at(39)],
        )
        .unwrap();
    }

    let asking = rows(&conn, &[]).unwrap();
    let waiting = &asking[0];
    assert_eq!(
        (asking.len(), waiting.id.as_str()),
        (1, "audit_validations:p1")
    );
    assert_eq!(waiting.compartment, ActivityCompartment::NeedsDecision);
    assert_eq!(waiting.title, "Kronn");
    assert_eq!(waiting.detail.as_deref(), Some("2"));
    assert_eq!(waiting.started_at, now() - Duration::minutes(40));
    let to = waiting.link.as_ref().unwrap();
    assert_eq!(
        (to.target, to.id.as_str()),
        (ActivityLinkTarget::Discussion, "val")
    );

    conn.execute(
        "INSERT INTO messages (id, discussion_id, role, content, timestamp, sort_order)
         VALUES ('end', 'val', 'Agent', 'KRONN:VALIDATION_COMPLETE', ?1, 2)",
        [at(5)],
    )
    .unwrap();
    let ready = rows(&conn, &[]).unwrap();
    let waiting = &ready[0];
    assert_eq!(waiting.detail, None);
    let to = waiting.link.as_ref().unwrap();
    assert_eq!(
        (to.target, to.id.as_str()),
        (ActivityLinkTarget::ProjectAudit, "p1")
    );

    // Asked again after the end: the agent's turn first, then the Audit tab.
    seed_running_turn(&conn);
    assert!(rows(&conn, &[]).unwrap().is_empty());
    conn.execute("DELETE FROM agent_dispatch_jobs", []).unwrap();
    assert_eq!(rows(&conn, &[]).unwrap(), ready);

    conn.execute("UPDATE audit_runs SET validated_at = ?1", [at(1)])
        .unwrap();
    assert!(rows(&conn, &[]).unwrap().is_empty());
}

#[test]
fn an_audit_that_waits_for_nobody_stays_out_of_the_bell() {
    let dir = tempfile::tempdir().unwrap();
    let conn = db();
    seed_finished_audit(&conn, dir.path());
    let waits = |audits: &[AuditProgress]| !rows(&conn, audits).unwrap().is_empty();
    assert!(waits(&[]));

    // Audited again right now.
    assert!(!waits(&[in_flight()]));

    // The agent is answering in the discussion: that turn has its own row.
    seed_running_turn(&conn);
    assert!(!waits(&[]));
    conn.execute("DELETE FROM agent_dispatch_jobs", []).unwrap();

    // Set aside by its owner.
    conn.execute("UPDATE discussions SET archived = 1", [])
        .unwrap();
    assert!(!waits(&[]));
    conn.execute("UPDATE discussions SET archived = 0", [])
        .unwrap();

    // Validated on another machine, as the repository says.
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(
        docs.join(".kronn.json"),
        r#"{"validated_at": "2026-11-10"}"#,
    )
    .unwrap();
    assert!(!waits(&[]));
    std::fs::remove_file(docs.join(".kronn.json")).unwrap();
    assert!(waits(&[]));

    // A newer run that stopped is resumed, not validated.
    conn.execute(
        "INSERT INTO audit_runs (id, project_id, kind, status, agent_type, started_at, ended_at)
         VALUES ('later', 'p1', 'Full', 'Interrupted', 'ClaudeCode', ?1, ?1)",
        [at(10)],
    )
    .unwrap();
    assert!(!waits(&[]));
}
