//! KT-2103 — the journal returns what each line says as fields, so the screen
//! words it in the reader's language; older lines keep only their English text.
use super::*;
use crate::core::trust_proof::{Binding, Channel};
use crate::db::migrations;

fn connection() -> Connection {
    let connection = Connection::open_in_memory().unwrap();
    connection.execute_batch("PRAGMA foreign_keys=ON;").unwrap();
    migrations::run(&connection).unwrap();
    connection
}

fn latest(conn: &Connection) -> TrustAuditEntry {
    audit_entries(conn, 1).unwrap().remove(0)
}

fn binding(channel: Channel, route: &str, object: &str) -> Binding {
    Binding {
        channel,
        route: route.into(),
        object: object.into(),
    }
}

#[test]
fn an_agent_level_line_names_the_agent_the_writer_and_the_level_before() {
    let conn = connection();
    set_agent_level(
        &conn,
        TrustScope::Instance,
        None,
        "Codex",
        TrustLevel::Full,
        AgentLevelOrigin::Human,
        "Romu",
    )
    .unwrap();
    let first = latest(&conn);
    assert_eq!(first.event, "setting");
    assert_eq!(first.agent.as_deref(), Some("Codex"));
    assert_eq!(first.level, TrustLevel::Full);
    assert_eq!(first.set_by, Some(TrustSetBy::Human));
    assert_eq!(first.set_by_name.as_deref(), Some("Romu"));
    assert_eq!(first.previous_level, None, "inherited");
    assert!(!first.confines_only && !first.cleared && !first.switch_migration);
    assert_eq!(first.proof_kind, None);

    set_agent_level(
        &conn,
        TrustScope::Instance,
        None,
        "Codex",
        TrustLevel::Standard,
        AgentLevelOrigin::Human,
        "human",
    )
    .unwrap();
    let second = latest(&conn);
    assert_eq!(second.level, TrustLevel::Standard);
    assert_eq!(second.previous_level, Some(TrustLevel::Full));
    assert_eq!(second.set_by, Some(TrustSetBy::Human));
    // The instance has no name for its owner: none is invented.
    assert_eq!(second.set_by_name, None);

    assert!(clear_agent_level(&conn, TrustScope::Instance, None, "Codex", "Romu").unwrap());
    let cleared = latest(&conn);
    assert!(cleared.cleared);
    assert_eq!(cleared.agent.as_deref(), Some("Codex"));
    assert_eq!(cleared.previous_level, Some(TrustLevel::Standard));
    assert_eq!(cleared.set_by_name.as_deref(), Some("Romu"));
}

#[test]
fn a_scope_level_line_has_no_agent() {
    let conn = connection();
    set_level(
        &conn,
        TrustScope::Room,
        Some("r1"),
        TrustLevel::Trusted,
        "Romu",
    )
    .unwrap();
    let line = latest(&conn);
    assert_eq!(line.agent, None);
    assert_eq!(line.source, TrustScope::Room);
    assert_eq!(line.source_id.as_deref(), Some("r1"));
    assert_eq!(line.level, TrustLevel::Trusted);
    assert_eq!(line.set_by, Some(TrustSetBy::Human));
    assert_eq!(line.previous_level, None);
    assert!(!line.confines_only);

    assert!(clear_level(&conn, TrustScope::Room, Some("r1"), "Romu").unwrap());
    let cleared = latest(&conn);
    assert!(cleared.cleared);
    assert_eq!(cleared.previous_level, Some(TrustLevel::Trusted));
}

/// The writer's kind comes from the call, never from its name: an owner whose
/// display name reads like the migration or the old switch is the owner.
#[test]
fn an_owner_named_like_the_migration_is_journalled_as_the_owner() {
    let conn = connection();
    for (room, name) in [("r1", "migration"), ("r2", "old switch")] {
        set_level(
            &conn,
            TrustScope::Room,
            Some(room),
            TrustLevel::Trusted,
            name,
        )
        .unwrap();
        let scope = latest(&conn);
        assert_eq!(scope.set_by, Some(TrustSetBy::Human), "{name}");
        assert_eq!(scope.set_by_name.as_deref(), Some(name));

        set_agent_level(
            &conn,
            TrustScope::Room,
            Some(room),
            "Codex",
            TrustLevel::Full,
            AgentLevelOrigin::Human,
            name,
        )
        .unwrap();
        assert_eq!(latest(&conn).set_by, Some(TrustSetBy::Human), "{name}");

        assert!(clear_agent_level(&conn, TrustScope::Room, Some(room), "Codex", name).unwrap());
        assert_eq!(latest(&conn).set_by, Some(TrustSetBy::Human), "{name}");
        assert!(clear_level(&conn, TrustScope::Room, Some(room), name).unwrap());
        assert_eq!(latest(&conn).set_by, Some(TrustSetBy::Human), "{name}");
    }
}

#[test]
fn a_write_without_the_gates_is_journalled_as_confining_only() {
    let conn = connection();
    set_agent_level_as(
        &conn,
        TrustScope::Instance,
        None,
        "Codex",
        TrustLevel::Full,
        AgentLevelOrigin::Human,
        "Romu",
        Gated::No,
    )
    .unwrap();
    let agent = latest(&conn);
    assert!(agent.confines_only);
    assert_eq!(agent.agent.as_deref(), Some("Codex"));

    set_level_as(
        &conn,
        TrustScope::Instance,
        None,
        TrustLevel::Trusted,
        "Romu",
        Gated::No,
    )
    .unwrap();
    assert!(latest(&conn).confines_only);
}

#[test]
fn the_boot_migration_names_itself_and_its_marker_is_an_event_without_agent() {
    let conn = connection();
    migrate_agent_switches(&conn, &[("Codex".to_owned(), true)]).unwrap();
    let journal = audit_entries(&conn, 10).unwrap();
    assert_eq!(journal.len(), 2, "{journal:?}");
    assert!(journal
        .iter()
        .all(|line| line.agent.as_deref() != Some(SWITCH_MIGRATION_MARKER)));

    let marker = &journal[0];
    assert!(marker.switch_migration);
    assert_eq!(marker.agent, None);
    assert_eq!(marker.set_by, Some(TrustSetBy::Migration));
    assert_eq!(
        marker.subject,
        "old per-agent switches carried into level rows"
    );

    let codex = &journal[1];
    assert!(!codex.switch_migration);
    assert_eq!(codex.agent.as_deref(), Some("Codex"));
    assert_eq!(codex.level, TrustLevel::Full);
    assert_eq!(codex.set_by, Some(TrustSetBy::Migration));
    assert_eq!(codex.set_by_name, None);
    assert_eq!(codex.previous_level, None);
}

#[test]
fn the_old_switch_turned_after_the_migration_is_named_as_such() {
    let conn = connection();
    migrate_agent_switches(&conn, &[("Codex".to_owned(), false)]).unwrap();
    apply_agent_switch(&conn, "Codex", true, "Romu").unwrap();
    let line = latest(&conn);
    assert_eq!(line.agent.as_deref(), Some("Codex"));
    assert_eq!(line.level, TrustLevel::Full);
    assert_eq!(line.set_by, Some(TrustSetBy::OldSwitch));
    assert_eq!(line.set_by_name, None);
}

/// A write that leaves a row as it is writes no line, so repeating it
/// cannot push older lines out; a real change still writes one.
#[test]
fn a_write_that_changes_nothing_adds_no_line() {
    let conn = connection();
    let lines = |conn: &Connection| audit_entries(conn, 100).unwrap().len();
    set_level(
        &conn,
        TrustScope::Instance,
        None,
        TrustLevel::Trusted,
        "Romu",
    )
    .unwrap();
    let agent = |conn: &Connection, origin| {
        set_agent_level(
            conn,
            TrustScope::Room,
            Some("r1"),
            "Codex",
            TrustLevel::Full,
            origin,
            "Romu",
        )
        .unwrap()
    };
    agent(&conn, AgentLevelOrigin::Human);
    let before = lines(&conn);

    set_level(
        &conn,
        TrustScope::Instance,
        None,
        TrustLevel::Trusted,
        "Romu",
    )
    .unwrap();
    // Without the gates, the same level of a row that grants still grants.
    set_level_as(
        &conn,
        TrustScope::Instance,
        None,
        TrustLevel::Trusted,
        "agent",
        Gated::No,
    )
    .unwrap();
    agent(&conn, AgentLevelOrigin::Human);
    assert!(!clear_level(&conn, TrustScope::Room, Some("r2"), "Romu").unwrap());
    assert!(!clear_agent_level(&conn, TrustScope::Room, Some("r2"), "Codex", "Romu").unwrap());
    assert_eq!(lines(&conn), before);
    assert_eq!(
        get_setting(&conn, TrustScope::Instance, None)
            .unwrap()
            .set_by
            .as_deref(),
        Some("Romu"),
        "the row keeps the writer the journal names"
    );

    // A row that only confined, now confirmed, is a change; so is a new origin.
    set_level_as(
        &conn,
        TrustScope::Room,
        Some("r3"),
        TrustLevel::Full,
        "agent",
        Gated::No,
    )
    .unwrap();
    set_level(
        &conn,
        TrustScope::Room,
        Some("r3"),
        TrustLevel::Full,
        "Romu",
    )
    .unwrap();
    assert!(!latest(&conn).confines_only);
    agent(&conn, AgentLevelOrigin::Migration);
    assert_eq!(lines(&conn), before + 3);
}

/// The old switch turned off only lowers and asks nothing: its lines are kept
/// with the lines any caller can write, and the one it writes on is the owner's.
#[test]
fn the_old_switch_turned_off_writes_ungated_lines() {
    let conn = connection();
    let newest_class = |conn: &Connection| -> String {
        conn.query_row(
            &format!("SELECT {KEPT_AS} FROM trust_audit_log ORDER BY rowid DESC LIMIT 1"),
            [],
            |row| row.get(0),
        )
        .unwrap()
    };
    migrate_agent_switches(&conn, &[("Codex".to_owned(), false)]).unwrap();
    apply_agent_switch(&conn, "Codex", true, "Romu").unwrap();
    assert_eq!(newest_class(&conn), "owner");
    apply_agent_switch(&conn, "Codex", false, "Romu").unwrap();
    assert!(latest(&conn).cleared);
    assert_eq!(newest_class(&conn), "unproven");

    // Under an instance at Accès complet, the switch turned off writes Standard.
    set_level(&conn, TrustScope::Instance, None, TrustLevel::Full, "Romu").unwrap();
    apply_agent_switch(&conn, "Codex", false, "Romu").unwrap();
    let line = latest(&conn);
    assert_eq!(
        (line.agent.as_deref(), line.level, line.cleared),
        (Some("Codex"), TrustLevel::Standard, false)
    );
    assert_eq!(newest_class(&conn), "unproven");
}

/// The old switch turned on twice writes its rows once.
#[test]
fn the_old_switch_turned_on_twice_adds_no_line() {
    let conn = connection();
    migrate_agent_switches(&conn, &[("Codex".to_owned(), false)]).unwrap();
    apply_agent_switch(&conn, "Codex", true, "Romu").unwrap();
    let before = audit_entries(&conn, 100).unwrap().len();
    apply_agent_switch(&conn, "Codex", true, "Romu").unwrap();
    assert_eq!(audit_entries(&conn, 100).unwrap().len(), before);
    assert_eq!(
        get_agent_level(&conn, TrustScope::Instance, None, "Codex")
            .unwrap()
            .map(|(level, _)| level),
        Some(TrustLevel::Full)
    );
}

/// Refused codes are kept apart from the line count: ten thousand
/// other lines (grant refusals here, which no lockout bounds) never push a
/// lockout alert out.
#[test]
fn a_lockout_alert_outlives_ten_thousand_other_lines() {
    let conn = connection();
    let spent = binding(Channel::Http, "DELETE /api/projects/{id}", "p1");
    record_proof(
        &conn,
        TrustProofKind::Code,
        Some(Refusal::locked(60)),
        &spent,
        "wrong — ALERT",
    )
    .unwrap();
    // One transaction: the same writer and pruning per line, ~0.3 s in debug.
    let flood = std::time::Instant::now();
    let tx = conn.unchecked_transaction().unwrap();
    for _ in 0..AUDIT_MAX_ROWS + 50 {
        record_proof(
            &tx,
            TrustProofKind::Grant,
            Some(Refusal::new(TrustProofRefusal::Invalid)),
            &spent,
            "refused (grant unknown, expired or for another call)",
        )
        .unwrap();
    }
    tx.commit().unwrap();
    eprintln!(
        "flood of {} lines: {:?}",
        AUDIT_MAX_ROWS + 50,
        flood.elapsed()
    );
    let journal = audit_entries(&conn, 2 * AUDIT_MAX_ROWS as usize).unwrap();
    assert!(
        journal.len() as i64 <= AUDIT_MAX_ROWS + 1,
        "{}",
        journal.len()
    );
    let alerts: Vec<_> = journal
        .iter()
        .filter(|line| line.proof_refusal == Some(TrustProofRefusal::Locked))
        .collect();
    assert_eq!(alerts.len(), 1, "the alert was pruned");
    assert_eq!(alerts[0].locked_secs, Some(60));
}

/// The refused codes have their own cap: storage stays bounded.
#[test]
fn refused_codes_are_kept_under_their_own_cap() {
    let conn = connection();
    let spent = binding(Channel::Http, "PUT /api/trust/instance", "instance");
    let refuse = |conn: &Connection, refusal| {
        record_proof(conn, TrustProofKind::Code, Some(refusal), &spent, "wrong").unwrap()
    };
    refuse(&conn, Refusal::locked(60));
    for _ in 0..AUDIT_MAX_REFUSALS {
        refuse(&conn, Refusal::new(TrustProofRefusal::Invalid));
    }
    assert_eq!(kept(&conn, Kept::Refusal), AUDIT_MAX_REFUSALS);
    // The oldest went first.
    assert!(audit_entries(&conn, 2 * AUDIT_MAX_REFUSALS as usize)
        .unwrap()
        .iter()
        .all(|line| line.proof_refusal != Some(TrustProofRefusal::Locked)));
}

fn kept(conn: &Connection, class: Kept) -> i64 {
    conn.query_row(
        &format!("SELECT COUNT(*) FROM trust_audit_log WHERE {KEPT_AS} = ?1"),
        [class.as_str()],
        |row| row.get(0),
    )
    .unwrap()
}

/// Two lines that needed the owner: a gated raise and the code it spent.
fn owner_lines(conn: &Connection) {
    set_level(
        conn,
        TrustScope::Room,
        Some("kept"),
        TrustLevel::Full,
        "Romu",
    )
    .unwrap();
    let spent = binding(Channel::Http, "PUT /api/trust/rooms/{id}", "kept");
    record_proof(conn, TrustProofKind::Code, None, &spent, "accepted").unwrap();
}

fn assert_owner_lines_listed(conn: &Connection) {
    let journal = audit_entries(conn, 4 * AUDIT_MAX_ROWS as usize).unwrap();
    assert!(
        journal.iter().any(|line| line.event == "setting"
            && line.source_id.as_deref() == Some("kept")
            && line.level == TrustLevel::Full),
        "the gated raise was pushed out"
    );
    assert!(
        journal.iter().any(|line| line.event == "proof"
            && line.proof_kind == Some(TrustProofKind::Code)
            && line.proof_object.as_deref() == Some("kept")),
        "the accepted code was pushed out"
    );
}

/// More lines than the general cap, in one transaction (same writer and pruning).
fn flood(conn: &Connection, line: impl Fn(&Connection, i64)) {
    let tx = conn.unchecked_transaction().unwrap();
    for n in 0..=AUDIT_MAX_ROWS {
        line(&tx, n);
    }
    tx.commit().unwrap();
}

#[test]
fn refused_grants_never_push_out_the_owners_lines() {
    let conn = connection();
    owner_lines(&conn);
    let call = binding(Channel::Http, "DELETE /api/projects/{id}", "p1");
    flood(&conn, |conn, _| {
        record_proof(
            conn,
            TrustProofKind::Grant,
            Some(Refusal::new(TrustProofRefusal::Invalid)),
            &call,
            "refused (grant unknown, expired or for another call)",
        )
        .unwrap()
    });
    assert_owner_lines_listed(&conn);
    assert_eq!(kept(&conn, Kept::Unproven), AUDIT_MAX_UNPROVEN);
}

#[test]
fn refusals_for_want_of_enrolment_never_push_out_the_owners_lines() {
    let conn = connection();
    owner_lines(&conn);
    let call = binding(
        Channel::Http,
        "POST /api/trust/proof/recovery-codes",
        "proof",
    );
    flood(&conn, |conn, _| {
        record_proof(
            conn,
            TrustProofKind::Code,
            Some(Refusal::new(TrustProofRefusal::NotEnrolled)),
            &call,
            "refused: no enrolment",
        )
        .unwrap()
    });
    assert_owner_lines_listed(&conn);
    assert_eq!(kept(&conn, Kept::Unproven), AUDIT_MAX_UNPROVEN);
}

#[test]
fn level_writes_without_the_gates_never_push_out_the_owners_lines() {
    let conn = connection();
    owner_lines(&conn);
    // A real change each time: the row is written, then dropped.
    flood(&conn, |conn, n| {
        if n % 2 == 0 {
            set_agent_level_as(
                conn,
                TrustScope::Room,
                Some("own"),
                "Codex",
                TrustLevel::Standard,
                AgentLevelOrigin::Human,
                "agent",
                Gated::No,
            )
            .unwrap();
        } else {
            assert!(clear_agent_level_as(
                conn,
                TrustScope::Room,
                Some("own"),
                "Codex",
                "agent",
                Gated::No
            )
            .unwrap());
        }
    });
    assert_owner_lines_listed(&conn);
    assert_eq!(kept(&conn, Kept::Unproven), AUDIT_MAX_UNPROVEN);
}

/// A line written before `facts` cannot say whether it needed the owner: it
/// stays under the general count.
#[test]
fn a_line_written_before_the_facts_still_goes_by_count() {
    let conn = connection();
    conn.execute(
        "INSERT INTO trust_audit_log (id, at, event, level, source, subject, detail) \
         VALUES ('old', ?1, 'setting', 'full', 'instance', 'trust level set to full', 'by Romu')",
        [Utc::now().to_rfc3339()],
    )
    .unwrap();
    owner_lines(&conn);
    {
        let tx = conn.unchecked_transaction().unwrap();
        let mut statement = tx
            .prepare(
                "INSERT INTO trust_audit_log (id, at, event, approval, level, source, subject, detail) \
                 VALUES (?1, ?2, 'grant', 'quick_exec_line', 'full', 'instance', 's', 'd')",
            )
            .unwrap();
        for _ in 1..AUDIT_MAX_ROWS {
            statement
                .execute(params![
                    uuid::Uuid::new_v4().to_string(),
                    Utc::now().to_rfc3339()
                ])
                .unwrap();
        }
        drop(statement);
        tx.commit().unwrap();
    }
    assert_eq!(kept(&conn, Kept::General), AUDIT_MAX_ROWS);
    // One more general line: the oldest of the class goes, the owner's stay.
    set_level(&conn, TrustScope::Instance, None, TrustLevel::Full, "Romu").unwrap();
    // A launch that names a room: one naming nothing is never granted.
    let granted = grant(
        &conn,
        &TrustOrigin::room("r"),
        TrustApproval::QuickExecLine,
        "exec",
        None,
        None,
    )
    .unwrap();
    assert!(granted.is_some());
    assert_eq!(kept(&conn, Kept::General), AUDIT_MAX_ROWS);
    let journal = audit_entries(&conn, 2 * AUDIT_MAX_ROWS as usize).unwrap();
    assert!(journal.iter().all(|line| line.id != "old"));
    assert_owner_lines_listed(&conn);
}

/// The SQL that prunes and the Rust that classes a written line agree on every
/// combination of what a line can say.
#[test]
fn the_stored_class_of_a_line_is_the_class_it_was_written_in() {
    let conn = connection();
    let kinds = [
        None,
        Some(TrustProofKind::Code),
        Some(TrustProofKind::Grant),
        Some(TrustProofKind::ConfirmationOnly),
        Some(TrustProofKind::AdminSecret),
    ];
    let refusals = [
        None,
        Some(TrustProofRefusal::Invalid),
        Some(TrustProofRefusal::NotEnrolled),
        Some(TrustProofRefusal::Locked),
        Some(TrustProofRefusal::RecoveryWhileLocked),
    ];
    let stored = |facts: Option<String>| -> String {
        conn.query_row(
            &format!("SELECT {KEPT_AS} FROM (SELECT ?1 AS facts)"),
            [facts],
            |row| row.get(0),
        )
        .unwrap()
    };
    for proof_kind in kinds {
        for proof_refusal in refusals {
            for gated in [false, true] {
                let facts = Facts {
                    proof_kind,
                    proof_refusal,
                    gated,
                    ..Facts::default()
                };
                assert_eq!(
                    stored(Some(serde_json::to_string(&facts).unwrap())),
                    kept_as(Some(&facts)).as_str(),
                    "{facts:?}"
                );
            }
        }
    }
    for facts in [
        Facts {
            grant_name: Some("Catalog".into()),
            ..Facts::default()
        },
        Facts {
            withdrawal: Some(TrustWithdrawal::LineRefused),
            ..Facts::default()
        },
    ] {
        assert_eq!(kept_as(Some(&facts)).as_str(), Kept::General.as_str());
        assert_eq!(
            stored(Some(serde_json::to_string(&facts).unwrap())),
            Kept::General.as_str()
        );
    }
    assert_eq!(stored(None), kept_as(None).as_str());
    assert_eq!(stored(Some("not json".into())), Kept::General.as_str());
}

#[test]
fn a_confirmation_alone_is_never_journalled_as_a_code() {
    let conn = connection();
    let spent = binding(Channel::Http, "POST /api/config/agent-access", "Codex");
    record_confirmation_only(&conn, &spent).unwrap();
    let line = latest(&conn);
    assert_eq!(line.event, "proof");
    assert_eq!(line.proof_kind, Some(TrustProofKind::ConfirmationOnly));
    assert_eq!(line.channel.as_deref(), Some("http"));
    assert_eq!(line.route.as_deref(), Some("POST /api/config/agent-access"));
    assert_eq!(line.proof_object.as_deref(), Some("Codex"));
    assert_eq!(line.proof_refusal, None);
    assert_eq!(line.agent, None);
    assert_eq!(line.set_by, None);
}

#[test]
fn a_code_line_says_whether_it_was_accepted_and_why_it_was_refused() {
    let conn = connection();
    let spent = binding(Channel::Bridge, "PUT /api/trust/instance", "instance");
    record_proof(&conn, TrustProofKind::Code, None, &spent, "accepted").unwrap();
    let accepted = latest(&conn);
    assert_eq!(accepted.event, "proof");
    assert_eq!(accepted.proof_kind, Some(TrustProofKind::Code));
    assert_eq!(accepted.channel.as_deref(), Some("bridge"));
    assert_eq!(accepted.route.as_deref(), Some("PUT /api/trust/instance"));
    assert_eq!(accepted.proof_object.as_deref(), Some("instance"));
    assert_eq!(accepted.proof_refusal, None);

    record_proof(
        &conn,
        TrustProofKind::Code,
        Some(Refusal::locked(60)),
        &spent,
        "wrong — ALERT",
    )
    .unwrap();
    let locked = latest(&conn);
    assert_eq!(locked.event, "proof_refused");
    assert_eq!(locked.proof_refusal, Some(TrustProofRefusal::Locked));
    assert_eq!(locked.locked_secs, Some(60));

    record_proof(
        &conn,
        TrustProofKind::Grant,
        Some(Refusal::new(TrustProofRefusal::Invalid)),
        &spent,
        "refused (grant unknown, expired or for another call)",
    )
    .unwrap();
    let grant = latest(&conn);
    assert_eq!(grant.proof_kind, Some(TrustProofKind::Grant));
    assert_eq!(grant.proof_refusal, Some(TrustProofRefusal::Invalid));
    assert_eq!(grant.locked_secs, None);
}

#[test]
fn an_enrolment_step_is_journalled_as_authorised_by_the_admin_secret() {
    let conn = connection();
    record_enrolment_step(&conn, "POST /api/trust/proof/enrol", Channel::Ui).unwrap();
    let line = latest(&conn);
    assert_eq!(line.event, "proof");
    assert_eq!(line.proof_kind, Some(TrustProofKind::AdminSecret));
    assert_eq!(line.channel.as_deref(), Some("ui"));
    assert_eq!(line.route.as_deref(), Some("POST /api/trust/proof/enrol"));
    assert_eq!(line.proof_object, None);
}

#[test]
fn a_line_written_before_the_facts_keeps_only_its_text_and_its_marker_names_no_agent() {
    let conn = connection();
    for (id, at, agent) in [
        ("old-codex", "2026-11-01T00:00:00Z", "Codex"),
        (
            "old-marker",
            "2026-11-02T00:00:00Z",
            SWITCH_MIGRATION_MARKER,
        ),
    ] {
        conn.execute(
            "INSERT INTO trust_audit_log (id, at, event, level, source, subject, detail, agent) \
             VALUES (?1, ?2, 'setting', 'full', 'instance', 'English subject', 'by migration; was inherited', ?3)",
            params![id, at, agent],
        )
        .unwrap();
    }
    let journal = audit_entries(&conn, 10).unwrap();
    let marker = journal.iter().find(|line| line.id == "old-marker").unwrap();
    assert_eq!(marker.agent, None);
    assert!(marker.switch_migration);
    assert_eq!(marker.set_by, None);

    let codex = journal.iter().find(|line| line.id == "old-codex").unwrap();
    assert_eq!(codex.agent.as_deref(), Some("Codex"));
    assert_eq!(
        codex.set_by, None,
        "no facts: the screen reads subject and detail"
    );
    assert_eq!(codex.previous_level, None);
    assert!(!codex.switch_migration && !codex.confines_only && !codex.cleared);
    assert_eq!(codex.subject, "English subject");
}
